//! Lock-free, zero-allocation audio timing, adaptive jitter buffering, laptop/IEM
//! anti-stutter heuristics, and click-free fractional ASRC drift pacers.

use std::collections::VecDeque;

use crate::domain::models::{AudioSource, AuditionTarget, ChannelState};

use super::routing_plan::PrimaryFeed;

/// Jitter-buffer pre-fill, adaptive burst-stutter cushion, & click-free fractional ASRC drift
/// controller for asynchronous USB/IEM capture & software loopback clocks.
pub(crate) struct JitterQueue {
    pub(crate) l: VecDeque<f32>,
    pub(crate) r: VecDeque<f32>,
    pub(crate) primed: bool,
    had_underrun: bool,
    /// Last popped input sample (coordinate `0.0`); `l[0]/r[0]` sits at coordinate `1.0`.
    prev_l: f32,
    prev_r: f32,
    /// Fractional interpolation offset in `[0.0, 1.0)`. `0.0` emits exact `prev`.
    phase: f64,
    /// Exponentially smoothed queue depth so 10 ms capture packet bursts never trigger pitch wobble.
    avg_len: f32,
    /// Last emitted output sample (used for smooth underrun decay and click-free fade-in).
    last_l: f32,
    last_r: f32,
    /// Remaining samples in the 32-sample smooth crossfade after recovering from an underrun.
    fade_in_rem: u16,
    fade_from_l: f32,
    fade_from_r: f32,
    /// Self-healing extra prefill frames added automatically after laptop/DPC burst underruns.
    pub(crate) adaptive_extra_frames: usize,
    /// Consecutive glitch-free blocks since last underrun; gently relaxes `adaptive_extra_frames`.
    stable_blocks: u32,
    /// Total underruns observed in this slot lifetime.
    pub(crate) underrun_count: u32,
}

impl JitterQueue {
    pub(crate) fn empty() -> Self {
        Self {
            l: VecDeque::new(),
            r: VecDeque::new(),
            primed: false,
            had_underrun: false,
            prev_l: 0.0,
            prev_r: 0.0,
            phase: 0.0,
            avg_len: 0.0,
            last_l: 0.0,
            last_r: 0.0,
            fade_in_rem: 0,
            fade_from_l: 0.0,
            fade_from_r: 0.0,
            adaptive_extra_frames: 0,
            stable_blocks: 0,
            underrun_count: 0,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_capacity(cap: usize) -> Self {
        let mut q = Self::empty();
        q.ensure_capacity(cap);
        q
    }

    pub(crate) fn ensure_capacity(&mut self, cap: usize) {
        if self.l.capacity() < cap {
            self.l.reserve(cap.saturating_sub(self.l.len()));
        }
        if self.r.capacity() < cap {
            self.r.reserve(cap.saturating_sub(self.r.len()));
        }
    }

    pub(crate) fn clear(&mut self) {
        self.l.clear();
        self.r.clear();
        self.primed = false;
        self.had_underrun = false;
        self.prev_l = 0.0;
        self.prev_r = 0.0;
        self.phase = 0.0;
        self.avg_len = 0.0;
        self.last_l = 0.0;
        self.last_r = 0.0;
        self.fade_in_rem = 0;
        self.fade_from_l = 0.0;
        self.fade_from_r = 0.0;
        self.adaptive_extra_frames = 0;
        self.stable_blocks = 0;
        self.underrun_count = 0;
    }

    pub(crate) fn release(&mut self) {
        self.clear();
        self.l.shrink_to_fit();
        self.r.shrink_to_fit();
    }

    #[inline]
    pub(crate) fn is_settled_silent(&self) -> bool {
        self.l.is_empty()
            && self.r.is_empty()
            && self.last_l == 0.0
            && self.last_r == 0.0
            && !self.primed
            && self.fade_in_rem == 0
    }

    #[inline]
    fn decay_step(&mut self) -> (f32, f32) {
        self.last_l *= 0.94;
        self.last_r *= 0.94;
        if self.last_l.abs() < 1e-6 {
            self.last_l = 0.0;
        }
        if self.last_r.abs() < 1e-6 {
            self.last_r = 0.0;
        }
        (self.last_l, self.last_r)
    }

    #[inline]
    fn record_underrun(&mut self, base_target: usize) {
        self.primed = false;
        self.had_underrun = true;
        self.underrun_count = self.underrun_count.saturating_add(1);
        self.stable_blocks = 0;
        let step_bump = (base_target / 4).max(128);
        let max_extra = base_target.saturating_mul(2).max(1_200);
        self.adaptive_extra_frames = self
            .adaptive_extra_frames
            .saturating_add(step_bump)
            .min(max_extra);
    }

    /// Pops `dst_l.len()` frames with smooth pre-fill cushion, click-free underrun decay &
    /// recovery fade-in, continuous fractional ASRC drift control, and 32-sample crossfade
    /// trim on severe stall overflows.
    #[cfg(test)]
    pub(crate) fn pop_into(&mut self, dst_l: &mut [f32], dst_r: &mut [f32], target: usize) {
        let target = target.max(32);
        self.pop_into_with_limit(dst_l, dst_r, target, target.saturating_mul(3));
    }

    /// Configurable-cushion variant used by USB mics, software loopbacks, and low-latency
    /// karaoke monitoring. Zero raw sample drops: normal clock drift is absorbed via smooth
    /// fractional linear interpolation (±0.5% max) with a bit-exact unity deadband.
    pub(crate) fn pop_into_with_limit(
        &mut self,
        dst_l: &mut [f32],
        dst_r: &mut [f32],
        target: usize,
        overflow_limit: usize,
    ) {
        let n = dst_l.len().min(dst_r.len());
        if n == 0 {
            return;
        }
        let base_target = target.max(32);
        let eff_target = base_target.saturating_add(self.adaptive_extra_frames);
        let eff_limit = overflow_limit
            .max(eff_target.saturating_mul(3))
            .max(eff_target.saturating_add(n.saturating_mul(4)));
        let mut len = self.l.len().min(self.r.len());
        if len > eff_limit {
            let drop_count = len - eff_target;
            let xfade = 32usize.min(eff_target).min(drop_count);
            for k in 0..xfade {
                let t = k as f32 / xfade as f32;
                let old_l = self.l[k];
                let old_r = self.r[k];
                let new_l = self.l[drop_count + k];
                let new_r = self.r[drop_count + k];
                self.l[drop_count + k] = old_l * (1.0 - t) + new_l * t;
                self.r[drop_count + k] = old_r * (1.0 - t) + new_r * t;
            }
            self.l.drain(..drop_count);
            self.r.drain(..drop_count);
            len = self.l.len().min(self.r.len());
            self.avg_len = len as f32;
            self.phase = 0.0;
        }

        if !self.primed {
            // After an underrun, re-prime once half the target arrives (at least one block)
            // so laptops/IEMs recover fast without a long dropout gap while ASRC refills gently.
            let reprime_threshold = if self.had_underrun {
                (eff_target / 2).max(n).min(eff_target)
            } else {
                eff_target
            };
            if len >= reprime_threshold {
                self.primed = true;
                self.avg_len = len as f32;
                self.phase = 0.0;
                if self.had_underrun || self.last_l.abs() > 1e-5 || self.last_r.abs() > 1e-5 {
                    self.fade_in_rem = 32;
                    self.fade_from_l = self.last_l;
                    self.fade_from_r = self.last_r;
                }
                self.had_underrun = false;
            } else {
                for (dl, dr) in dst_l[..n].iter_mut().zip(&mut dst_r[..n]) {
                    let (l, r) = self.decay_step();
                    *dl = l;
                    *dr = r;
                }
                return;
            }
        }

        // Smooth queue depth so 10 ms loopback packet arrivals do not jitter pitch.
        self.avg_len = self.avg_len * 0.92 + (len as f32) * 0.08;
        let deadband = (eff_target / 2).max(n) as f32;
        let err = self.avg_len - eff_target as f32;
        let step: f64 = if err > deadband {
            let excess = f64::from(err - deadband);
            (1.0 + excess * 0.000_012).clamp(1.000_05, 1.005)
        } else if err < -deadband {
            let deficit = f64::from(-deadband - err);
            (1.0 - deficit * 0.000_012).clamp(0.995, 0.999_95)
        } else {
            if self.phase < 1e-4 {
                self.phase = 0.0;
            }
            1.0
        };

        // Fast bit-exact unity path when clocks match within deadband.
        if (step - 1.0).abs() < 1e-9 && self.phase == 0.0 && self.fade_in_rem == 0 {
            let mut block_underran = false;
            for (dl, dr) in dst_l[..n].iter_mut().zip(&mut dst_r[..n]) {
                match (self.l.pop_front(), self.r.pop_front()) {
                    (Some(sl), Some(sr)) => {
                        self.prev_l = sl;
                        self.prev_r = sr;
                        self.last_l = sl;
                        self.last_r = sr;
                        *dl = sl;
                        *dr = sr;
                    }
                    _ => {
                        if !block_underran {
                            self.record_underrun(base_target);
                            block_underran = true;
                        }
                        let (l, r) = self.decay_step();
                        *dl = l;
                        *dr = r;
                    }
                }
            }
            if !block_underran && self.adaptive_extra_frames > 0 {
                self.stable_blocks = self.stable_blocks.saturating_add(1);
                if self.stable_blocks >= 3_000 {
                    self.stable_blocks = 0;
                    self.adaptive_extra_frames = self.adaptive_extra_frames.saturating_sub(32);
                }
            }
            return;
        }

        // Continuous fractional-interpolation ASRC + smooth recovery fade-in.
        let mut block_underran = false;
        for (dl, dr) in dst_l[..n].iter_mut().zip(&mut dst_r[..n]) {
            if !self.primed {
                let (l, r) = self.decay_step();
                *dl = l;
                *dr = r;
                continue;
            }
            let mut underran = false;
            self.phase += step;
            while self.phase >= 1.0 {
                match (self.l.pop_front(), self.r.pop_front()) {
                    (Some(sl), Some(sr)) => {
                        self.prev_l = sl;
                        self.prev_r = sr;
                        self.phase -= 1.0;
                    }
                    _ => {
                        underran = true;
                        break;
                    }
                }
            }
            if underran {
                self.record_underrun(base_target);
                block_underran = true;
                self.phase = 0.0;
                self.fade_in_rem = 0;
                let (l, r) = self.decay_step();
                *dl = l;
                *dr = r;
                continue;
            }
            let frac = self.phase as f32;
            let (mut ol, mut or) = if frac > 0.0 {
                if let (Some(&nl), Some(&nr)) = (self.l.front(), self.r.front()) {
                    (
                        self.prev_l + (nl - self.prev_l) * frac,
                        self.prev_r + (nr - self.prev_r) * frac,
                    )
                } else {
                    (self.prev_l, self.prev_r)
                }
            } else {
                (self.prev_l, self.prev_r)
            };
            if self.fade_in_rem > 0 {
                let done = 32.0 - f32::from(self.fade_in_rem);
                let t = (done / 32.0).clamp(0.0, 1.0);
                ol = self.fade_from_l * (1.0 - t) + ol * t;
                or = self.fade_from_r * (1.0 - t) + or * t;
                self.fade_in_rem -= 1;
            }
            self.last_l = ol;
            self.last_r = or;
            *dl = ol;
            *dr = or;
        }
        if !block_underran && self.adaptive_extra_frames > 0 {
            self.stable_blocks = self.stable_blocks.saturating_add(1);
            if self.stable_blocks >= 3_000 {
                self.stable_blocks = 0;
                self.adaptive_extra_frames = self.adaptive_extra_frames.saturating_sub(32);
            }
        }
    }
}

/// Detects laptop integrated audio codecs (Realtek/AMD ACP/Conexant/Intel SST),
/// ASUS/laptop vendor APOs, Bluetooth HFP headsets, and USB-C TRRS IEM inline-mic dongles
/// whose Windows shared engines exhibit DPC or packet-burst jitter.
/// Dedicated pro audio interfaces / studio DACs are explicitly excluded so only consumer
/// combo headsets/laptop codecs trigger automatic safe buffering.
pub(crate) fn is_combo_headset_or_laptop_codec(
    render_name: &str,
    capture_name: Option<&str>,
) -> bool {
    const PRO_INTERFACES: &[&str] = &[
        "focusrite",
        "scarlett",
        "audient",
        "motu",
        "rme",
        "steinberg",
        "presonus",
        "ssl",
        "universal audio",
        "volt",
        "behringer",
        "topping",
        "schiit",
        "fiio",
        "ifiaudio",
        "goxlr",
        "elgato wave",
    ];
    const MARKERS: &[&str] = &[
        "realtek",
        "amd high definition",
        "amd audio",
        "amd acp",
        "conexant",
        "synaptics",
        "idt",
        "intel smart sound",
        "intel(r) smart sound",
        "sst",
        "nahimic",
        "sonic studio",
        "asus",
        "hands-free",
        "ag audio",
        "headset",
        "earphone",
        "hyperx",
        "razer",
        "logitech",
        "steelseries",
        "corsair",
        "trrs",
        "usb-c",
        "alc",
        "cx31993",
        "jcally",
        "ab13x",
        "kt02h20",
        "apple usb-c",
    ];
    let matches_any = |s: &str, list: &[&str]| {
        let lower = s.to_ascii_lowercase();
        list.iter().any(|m| lower.contains(m))
    };
    if matches_any(render_name, MARKERS) || capture_name.is_some_and(|c| matches_any(c, MARKERS)) {
        return true;
    }
    if matches_any(render_name, PRO_INTERFACES)
        || capture_name.is_some_and(|c| matches_any(c, PRO_INTERFACES))
    {
        return false;
    }
    // Check if generic render & capture share the same parent hardware device tag inside `(...)`.
    if let (Some(cap), Some(r_paren)) = (capture_name, extract_paren_device_tag(render_name)) {
        if let Some(c_paren) = extract_paren_device_tag(cap) {
            let r_low = r_paren.to_ascii_lowercase();
            let c_low = c_paren.to_ascii_lowercase();
            if !r_low.is_empty() && r_low == c_low {
                return true;
            }
        }
    }
    false
}

fn extract_paren_device_tag(name: &str) -> Option<&str> {
    let start = name.rfind('(')?;
    let end = name[start + 1..].rfind(')')?;
    let inner = name[start + 1..start + 1 + end].trim();
    (!inner.is_empty()).then_some(inner)
}

/// Computes a safe WASAPI shared-mode primary render buffer duration (in 100-ns units).
///
/// Always ensures at least 2x the device's default engine period (min 20 ms), or 3x period
/// (min 30 ms, capped at 60 ms) for laptop Realtek/AMD ACP codecs, TRRS IEM inline mics,
/// or explicit `safe_buffer_mode`.
pub(crate) fn recommended_shared_render_buffer_hns(
    config_hns: i64,
    default_period_hns: i64,
    is_combo_or_laptop: bool,
    safe_mode: bool,
) -> i64 {
    let period = default_period_hns.clamp(50_000, 300_000);
    if is_combo_or_laptop || safe_mode {
        let floor = period.saturating_mul(3).max(300_000);
        config_hns.max(floor).clamp(300_000, 600_000)
    } else {
        let floor = period.saturating_mul(2).max(200_000);
        config_hns.max(floor)
    }
}

/// True when a channel requested the low-latency karaoke/anti-feedback capture path.
pub(crate) fn is_low_latency_mic_channel(ch: &ChannelState) -> bool {
    !ch.dsp_chain.dsp_bypass
        && ch.dsp_chain.anti_feedback.enabled
        && ch.dsp_chain.anti_feedback.low_latency_mic
}

/// Computes `(prefill_target, overflow_limit)` in frames for a channel's capture `JitterQueue`.
pub(crate) fn capture_jitter_limits(
    sample_rate: u32,
    frames: usize,
    low_latency: bool,
) -> (usize, usize) {
    let sr = sample_rate.max(1) as usize;
    if low_latency {
        // ~4 ms pre-fill (min 32, max 256 frames) and tight ~8–10 ms overflow trim for karaoke.
        let target = (sr / 250).max(frames / 2).clamp(32, 256);
        let limit = (target.saturating_mul(2)).max(frames.saturating_add(64));
        (target, limit)
    } else {
        let target = (sr / 50).max(frames.saturating_mul(2));
        (
            target,
            target
                .saturating_mul(3)
                .max(target.saturating_add(frames.saturating_mul(4))),
        )
    }
}

/// Tighter `(prefill_target, overflow_limit)` for OS software loopback & per-app loopback streams
/// (clocked by `audiodg.exe` in ~10 ms packets: ~15 ms cushion absorbs 10 ms bursts cleanly
/// without starving or false-tripping overflow trim).
pub(crate) fn loopback_jitter_limits(sample_rate: u32, frames: usize) -> (usize, usize) {
    let sr = sample_rate.max(1) as usize;
    let target = (sr / 65).max(frames.saturating_mul(2)); // ~15.4 ms @ 48 kHz (738 frames)
    let limit = target
        .saturating_mul(3)
        .max(target.saturating_add(frames.saturating_mul(4)));
    (target, limit)
}

/// Resolves per-slot capture jitter `(target, limit)`, giving laptop/IEM-with-mic setups
/// an extra ~25 ms cushion instead of tight 4 ms karaoke thresholds.
pub(crate) fn effective_capture_jitter_limits(
    sample_rate: u32,
    frames: usize,
    source: &AudioSource,
    low_latency_mic: bool,
    safe_laptop_mode: bool,
) -> (usize, usize) {
    if safe_laptop_mode && !is_software_loopback_source(source) {
        let sr = sample_rate.max(1) as usize;
        let target = (sr / 40).max(frames.saturating_mul(3));
        let limit = target
            .saturating_mul(3)
            .max(target.saturating_add(frames.saturating_mul(4)));
        return (target, limit);
    }
    if low_latency_mic {
        capture_jitter_limits(sample_rate, frames, true)
    } else if is_software_loopback_source(source) {
        loopback_jitter_limits(sample_rate, frames)
    } else {
        capture_jitter_limits(sample_rate, frames, false)
    }
}

/// True when `source` is a software/process loopback clocked by Windows `audiodg.exe`.
pub(crate) fn is_software_loopback_source(source: &AudioSource) -> bool {
    matches!(
        source,
        AudioSource::DefaultSystemLoopback
            | AudioSource::LoopbackDevice { .. }
            | AudioSource::Application { .. }
    )
}

/// Target pre-write hardware padding (in frames) for secondary `PollingShared`/`PollingExclusive`
/// render endpoints: leaves ~12–18 ms of underrun armor across 10 ms Windows shared-mode wakes
/// while keeping total latency far below 100% buffer bloat.
pub(crate) fn secondary_target_padding(
    sample_rate: u32,
    frames: usize,
    buffer_size: usize,
) -> usize {
    let sr = sample_rate.max(1) as usize;
    let desired = (sr / 58).max(frames.saturating_mul(3)); // ~17.2 ms @ 48 kHz (827 frames)
    let max_safe = ((buffer_size * 2) / 5).max(frames.min(buffer_size));
    desired.min(max_safe).max(32.min(buffer_size))
}

/// Click-free continuous fractional-interpolation ASRC pacer for secondary render streams
/// driven by a different hardware crystal than the primary clocking output.
#[derive(Debug, Clone)]
pub(crate) struct SecondaryPacer {
    /// Last raw input sample of the previous block (virtual coordinate `0.0`; new `l[0]` is `1.0`).
    prev_in_l: f32,
    prev_in_r: f32,
    /// Continuous fractional read cursor (`1.0` = exact `l[0]`).
    pub(crate) read_pos: f64,
    /// Smoothed resampling step (`1.0` = unity, `< 1.0` expands for fast DAC, `> 1.0` compresses for slow DAC).
    pub(crate) step: f64,
    /// Exponentially smoothed wake-boundary hardware padding.
    avg_padding: f32,
    avg_initialized: bool,
    /// Last emitted output sample (used for smooth underrun decay and fade-in recovery).
    last_out_l: f32,
    last_out_r: f32,
    /// Remaining samples in the smooth crossfade ramp after underrun/stall/feed switch.
    fade_in_rem: u16,
    fade_total: f32,
    fade_from_l: f32,
    fade_from_r: f32,
}

impl SecondaryPacer {
    pub(crate) fn new() -> Self {
        Self {
            prev_in_l: 0.0,
            prev_in_r: 0.0,
            read_pos: 1.0,
            step: 1.0,
            avg_padding: 0.0,
            avg_initialized: false,
            last_out_l: 0.0,
            last_out_r: 0.0,
            fade_in_rem: 0,
            fade_total: 32.0,
            fade_from_l: 0.0,
            fade_from_r: 0.0,
        }
    }

    /// Triggers a click-free crossfade from the last emitted sample over `frames` samples.
    pub(crate) fn trigger_crossfade(&mut self, frames: u16) {
        self.fade_from_l = self.last_out_l;
        self.fade_from_r = self.last_out_r;
        self.fade_in_rem = frames;
        self.fade_total = f32::from(frames.max(1));
    }

    /// Resamples/paces one stereo block into `out_l`/`out_r` without heap allocation (once primed).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn pace_block(
        &mut self,
        l: &[f32],
        r: &[f32],
        padding: usize,
        buffer_size: usize,
        target_pad: usize,
        update_clock: bool,
        out_l: &mut Vec<f32>,
        out_r: &mut Vec<f32>,
    ) {
        out_l.clear();
        out_r.clear();
        if !self.read_pos.is_finite() || !self.step.is_finite() {
            self.read_pos = 1.0;
            self.step = 1.0;
        }
        let block_len = l.len().min(r.len());
        let available = buffer_size.saturating_sub(padding);
        if block_len == 0 {
            return;
        }
        if available == 0 {
            self.prev_in_l = l[block_len - 1];
            self.prev_in_r = r[block_len - 1];
            self.read_pos = 1.0;
            self.trigger_crossfade(32);
            return;
        }

        let target = target_pad.clamp(32.min(buffer_size), (buffer_size / 2).max(1));

        // 1. Hardware underrun (`padding == 0`): prepend smooth decay cushion and fade audio back in.
        if padding == 0 {
            let want_prepend = target.saturating_sub(block_len);
            let prepend_decay = want_prepend.min(available.saturating_sub(block_len));
            for _ in 0..prepend_decay {
                self.last_out_l *= 0.92;
                self.last_out_r *= 0.92;
                if self.last_out_l.abs() < 1e-6 {
                    self.last_out_l = 0.0;
                }
                if self.last_out_r.abs() < 1e-6 {
                    self.last_out_r = 0.0;
                }
                out_l.push(self.last_out_l);
                out_r.push(self.last_out_r);
            }
            self.read_pos = 1.0;
            self.step = 1.0;
            self.avg_padding = target as f32;
            self.avg_initialized = true;
            self.trigger_crossfade(32);
        } else if update_clock {
            if !self.avg_initialized {
                self.avg_padding = padding as f32;
                self.avg_initialized = true;
            } else {
                self.avg_padding = self.avg_padding * 0.88 + (padding as f32) * 0.12;
            }
            let deadband = (target / 3).max(128) as f32;
            let err = self.avg_padding - target as f32;
            let urgent_low = target / 3;
            let urgent_high = (buffer_size.saturating_mul(3)) / 4;
            let target_step: f64 = if padding < urgent_low {
                0.992
            } else if padding > urgent_high {
                1.015
            } else if err > deadband {
                (1.0 + f64::from(err - deadband) * 0.000_012).clamp(1.000_05, 1.005)
            } else if err < -deadband {
                (1.0 - f64::from(-deadband - err) * 0.000_012).clamp(0.995, 0.999_95)
            } else {
                1.0
            };
            self.step = self.step * 0.75 + target_step * 0.25;
            if target_step == 1.0 && (self.step - 1.0).abs() < 5e-5 {
                self.step = 1.0;
                if (self.read_pos - 1.0).abs() < 1e-4 {
                    self.read_pos = 1.0;
                }
            }
        }

        let remaining_avail = available.saturating_sub(out_l.len());
        if (self.step - 1.0).abs() < 1e-9
            && (self.read_pos - 1.0).abs() < 1e-9
            && self.fade_in_rem == 0
            && remaining_avail >= block_len
        {
            out_l.extend_from_slice(&l[..block_len]);
            out_r.extend_from_slice(&r[..block_len]);
            self.prev_in_l = l[block_len - 1];
            self.prev_in_r = r[block_len - 1];
            self.last_out_l = self.prev_in_l;
            self.last_out_r = self.prev_in_r;
            return;
        }

        let end_pos = block_len as f64;
        while self.read_pos <= end_pos && out_l.len() < available {
            let p = self.read_pos;
            let (mut ol, mut or) = if p <= 0.0 {
                (self.prev_in_l, self.prev_in_r)
            } else if p >= end_pos {
                (l[block_len - 1], r[block_len - 1])
            } else {
                let i0 = p.floor() as usize;
                let frac = (p - i0 as f64) as f32;
                let (s0l, s0r) = if i0 == 0 {
                    (self.prev_in_l, self.prev_in_r)
                } else {
                    (l[i0 - 1], r[i0 - 1])
                };
                let (s1l, s1r) = (l[i0], r[i0]);
                (s0l + (s1l - s0l) * frac, s0r + (s1r - s0r) * frac)
            };
            if self.fade_in_rem > 0 {
                let total = self.fade_total.max(1.0);
                let done = total - f32::from(self.fade_in_rem);
                let t = (done / total).clamp(0.0, 1.0);
                ol = self.fade_from_l * (1.0 - t) + ol * t;
                or = self.fade_from_r * (1.0 - t) + or * t;
                self.fade_in_rem -= 1;
            }
            out_l.push(ol);
            out_r.push(or);
            self.last_out_l = ol;
            self.last_out_r = or;
            self.read_pos += self.step;
        }

        if self.read_pos <= end_pos {
            self.read_pos = 1.0;
            self.trigger_crossfade(32);
        } else {
            self.read_pos = (self.read_pos - end_pos).clamp(0.0, 2.0);
        }
        self.prev_in_l = l[block_len - 1];
        self.prev_in_r = r[block_len - 1];
    }
}

/// Zero-allocation crossfader for `primary` (`A1`) output transitions across `PrimaryFeed` and
/// `AuditionTarget` changes so listening switches never pop or click.
#[derive(Debug, Clone)]
pub(crate) struct PrimaryCrossfader {
    pub(crate) prev_feed: PrimaryFeed,
    pub(crate) prev_target: AuditionTarget,
    rem: u16,
    total: f32,
    from_l: f32,
    from_r: f32,
    last_l: f32,
    last_r: f32,
}

impl PrimaryCrossfader {
    pub(crate) fn new() -> Self {
        Self {
            prev_feed: PrimaryFeed::Silent,
            prev_target: AuditionTarget::Monitor,
            rem: 0,
            total: 64.0,
            from_l: 0.0,
            from_r: 0.0,
            last_l: 0.0,
            last_r: 0.0,
        }
    }

    pub(crate) fn apply_in_place(
        &mut self,
        feed: PrimaryFeed,
        target: AuditionTarget,
        l: &mut [f32],
        r: &mut [f32],
    ) {
        let n = l.len().min(r.len());
        if n == 0 {
            return;
        }
        if self.prev_feed != feed || self.prev_target != target {
            self.from_l = self.last_l;
            self.from_r = self.last_r;
            self.rem = 64;
            self.total = 64.0;
            self.prev_feed = feed;
            self.prev_target = target;
        }
        if self.rem > 0 {
            let total = self.total.max(1.0);
            for (sl, sr) in l[..n].iter_mut().zip(&mut r[..n]) {
                if self.rem == 0 {
                    break;
                }
                let done = total - f32::from(self.rem);
                let t = (done / total).clamp(0.0, 1.0);
                let nl = if sl.is_finite() { *sl } else { 0.0 };
                let nr = if sr.is_finite() { *sr } else { 0.0 };
                *sl = self.from_l * (1.0 - t) + nl * t;
                *sr = self.from_r * (1.0 - t) + nr * t;
                self.rem -= 1;
            }
        }
        let tail_l = l[n - 1];
        let tail_r = r[n - 1];
        self.last_l = if tail_l.is_finite() { tail_l } else { 0.0 };
        self.last_r = if tail_r.is_finite() { tail_r } else { 0.0 };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::models::{ChannelConfig, ChannelKind};

    #[test]
    fn jitter_queue_prefills_decays_smoothly_and_crossfades_overflow() {
        let mut q = JitterQueue::with_capacity(4_096);
        let target = 64usize;
        let mut out_l = [0.0f32; 32];
        let mut out_r = [0.0f32; 32];

        for _ in 0..32 {
            q.l.push_back(0.8);
            q.r.push_back(0.8);
        }
        q.pop_into(&mut out_l, &mut out_r, target);
        assert!(!q.primed);
        assert_eq!(q.l.len(), 32);
        assert!(out_l.iter().all(|&s| s == 0.0));

        for _ in 0..32 {
            q.l.push_back(0.8);
            q.r.push_back(0.8);
        }
        q.pop_into(&mut out_l, &mut out_r, target);
        assert!(q.primed);
        assert!(out_l.iter().all(|&s| (s - 0.8).abs() < 1e-6));

        let mut big_l = [0.0f32; 64];
        let mut big_r = [0.0f32; 64];
        q.pop_into(&mut big_l, &mut big_r, target);
        assert!(!q.primed);
        assert!((big_l[31] - 0.8).abs() < 1e-6);
        assert!(
            (big_l[32] - 0.8 * 0.94).abs() < 1e-5,
            "first underrun sample must decay smoothly, got {}",
            big_l[32]
        );
        assert!(big_l[63] < big_l[32] && big_l[63] > 0.0);

        q.clear();
        for _ in 0..100 {
            q.l.push_back(0.2);
            q.r.push_back(0.2);
        }
        for _ in 0..150 {
            q.l.push_back(0.9);
            q.r.push_back(0.9);
        }
        q.pop_into(&mut out_l, &mut out_r, target);
        assert!(q.primed);
        assert_eq!(q.l.len(), target - 32);
        assert!((out_l[0] - 0.2).abs() < 1e-5);
        assert!(out_l[16] > 0.45 && out_l[16] < 0.65);
        assert!(out_l[31] > 0.85);
    }

    #[test]
    fn jitter_queue_adapts_cushion_on_repeated_laptop_bursts_and_reprimes_fast() {
        let mut q = JitterQueue::with_capacity(8_192);
        let base_target = 256usize;
        let limit = 1_536usize;
        let mut out_l = [0.0f32; 128];
        let mut out_r = [0.0f32; 128];

        // Prime initial steady stream.
        for _ in 0..base_target {
            q.l.push_back(0.5);
            q.r.push_back(0.5);
        }
        q.pop_into_with_limit(&mut out_l, &mut out_r, base_target, limit);
        assert!(q.primed);
        assert_eq!(q.adaptive_extra_frames, 0);

        // Drain the rest and force an underrun.
        q.pop_into_with_limit(&mut out_l, &mut out_r, base_target, limit);
        q.pop_into_with_limit(&mut out_l, &mut out_r, base_target, limit);
        assert!(!q.primed);
        assert_eq!(q.underrun_count, 1);
        assert!(
            q.adaptive_extra_frames >= 128,
            "underrun must raise adaptive cushion, got {}",
            q.adaptive_extra_frames
        );

        // Fast recovery re-primes at half the expanded target (~192) instead of waiting for full ~384.
        let half = (base_target + q.adaptive_extra_frames) / 2;
        for _ in 0..half.max(128) {
            q.l.push_back(0.6);
            q.r.push_back(0.6);
        }
        q.pop_into_with_limit(&mut out_l, &mut out_r, base_target, limit);
        assert!(
            q.primed,
            "post-underrun queue must re-prime rapidly at half expanded target"
        );
    }

    #[test]
    fn combo_headset_and_amd_vivobook_realtek_codecs_detected() {
        assert!(is_combo_headset_or_laptop_codec(
            "Speakers (Realtek(R) Audio)",
            Some("Microphone Array (AMD Audio Device)")
        ));
        assert!(is_combo_headset_or_laptop_codec(
            "Headphones (JCALLY JM6 Pro)",
            Some("Microphone (JCALLY JM6 Pro)")
        ));
        assert!(is_combo_headset_or_laptop_codec(
            "Headphones (Moondrop May USB-C)",
            None
        ));
        assert!(is_combo_headset_or_laptop_codec(
            "Speakers (ASUS Sonic Studio Virtual Mixer)",
            None
        ));
        assert!(is_combo_headset_or_laptop_codec(
            "Headset Earphone (HyperX Cloud II)",
            Some("Headset Microphone (HyperX Cloud II)")
        ));
        // Pro studio interfaces & dedicated desktop DAC + mic are NOT treated as combo laptop codecs.
        assert!(!is_combo_headset_or_laptop_codec(
            "Speakers (Focusrite USB Audio)",
            Some("Analogue 1 + 2 (Focusrite USB Audio)")
        ));
        assert!(!is_combo_headset_or_laptop_codec(
            "Speakers (2- Topping DX3 Pro+)",
            Some("Microphone (Elgato Wave:3)")
        ));
    }

    #[test]
    fn shared_render_buffer_hns_respects_double_and_triple_period_floors() {
        // Desktop DAC with 53,333 hns (5.3ms) request on 10 ms period -> >= 20 ms double-buffered.
        assert_eq!(
            recommended_shared_render_buffer_hns(53_333, 100_000, false, false),
            200_000
        );
        // Laptop Realtek / AMD ACP / IEM combo -> >= 30 ms triple-buffered.
        assert_eq!(
            recommended_shared_render_buffer_hns(53_333, 100_000, true, false),
            300_000
        );
        // Explicit safe_buffer_mode with larger 15 ms engine period -> 45 ms.
        assert_eq!(
            recommended_shared_render_buffer_hns(53_333, 150_000, false, true),
            450_000
        );
        // Effective capture limits override low-latency 4 ms bypass on safe laptop mode.
        let (safe_target, safe_limit) =
            effective_capture_jitter_limits(48_000, 256, &AudioSource::DefaultInput, true, true);
        assert!(safe_target >= 1_200 && safe_limit >= safe_target * 3);
    }

    #[test]
    fn low_latency_mic_jitter_limits_bypass_20ms_cushion() {
        let (norm_target, norm_limit) = capture_jitter_limits(48_000, 256, false);
        let (low_target, low_limit) = capture_jitter_limits(48_000, 256, true);
        assert!(norm_target >= 960, "normal cushion should be ~20 ms");
        assert!(
            low_target <= 256 && low_limit < norm_target && low_limit < norm_limit,
            "low-latency mic path must drop well below normal 20 ms cushion: target={low_target}, limit={low_limit}"
        );

        let mut ch = ChannelState::from_config(
            ChannelConfig {
                name: "Mic".into(),
                kind: ChannelKind::Mic,
                input_device_id: None,
                color_accent: None,
                source: None,
            },
            0,
        );
        assert!(!is_low_latency_mic_channel(&ch));
        ch.dsp_chain.anti_feedback.enabled = true;
        ch.dsp_chain.anti_feedback.low_latency_mic = true;
        assert!(is_low_latency_mic_channel(&ch));
        ch.dsp_chain.dsp_bypass = true;
        assert!(!is_low_latency_mic_channel(&ch));
    }

    #[test]
    fn secondary_pacer_absorbs_crystal_drift_smoothly_without_step_clicks() {
        let buf = 2_048;
        let block = 256;
        let target = secondary_target_padding(48_000, block, buf);
        assert!(
            target >= 720 && target <= buf / 2,
            "target padding should give solid >10 ms wake armor inside 42 ms buffer, got {target}"
        );

        let mut pacer = SecondaryPacer::new();
        let mut out_l = Vec::with_capacity(2_048);
        let mut out_r = Vec::with_capacity(2_048);

        let sine = |start: usize, len: usize| -> Vec<f32> {
            (0..len)
                .map(|k| {
                    (2.0 * std::f32::consts::PI * 1_500.0 * (start + k) as f32 / 48_000.0).sin()
                        * 0.6
                })
                .collect()
        };
        let b0 = sine(0, block);
        pacer.pace_block(&b0, &b0, target, buf, target, true, &mut out_l, &mut out_r);
        assert_eq!(out_l, b0, "steady state inside deadband must be bit-exact");

        let mut prev_sample = *out_l.last().unwrap();
        let max_expected_step = 0.6 * (2.0 * std::f32::consts::PI * 1_500.0 / 48_000.0) * 1.15;
        let mut expanded_total = 0usize;
        for blk in 1..40 {
            let sig = sine(blk * block, block);
            pacer.pace_block(
                &sig,
                &sig,
                target / 4,
                buf,
                target,
                true,
                &mut out_l,
                &mut out_r,
            );
            expanded_total += out_l.len();
            for &s in &out_l {
                assert!(
                    (s - prev_sample).abs() <= max_expected_step,
                    "fast-clock ASRC step click detected: {} -> {} (diff {})",
                    prev_sample,
                    s,
                    (s - prev_sample).abs()
                );
                prev_sample = s;
            }
        }
        assert!(expanded_total > 39 * block);

        let mut compressed_total = 0usize;
        for blk in 40..80 {
            let sig = sine(blk * block, block);
            pacer.pace_block(
                &sig,
                &sig,
                (buf * 4) / 5,
                buf,
                target,
                true,
                &mut out_l,
                &mut out_r,
            );
            compressed_total += out_l.len();
            for &s in &out_l {
                assert!(
                    (s - prev_sample).abs() <= max_expected_step,
                    "slow-clock ASRC step click detected: {} -> {} (diff {})",
                    prev_sample,
                    s,
                    (s - prev_sample).abs()
                );
                prev_sample = s;
            }
        }
        assert!(compressed_total < 40 * block);

        let b80 = sine(80 * block, block);
        pacer.pace_block(&b80, &b80, 0, buf, target, true, &mut out_l, &mut out_r);
        assert!(out_l.len() > block && out_l.len() <= buf);
        for &s in &out_l {
            assert!(
                (s - prev_sample).abs() <= max_expected_step.max(0.15),
                "underrun recovery click detected: {} -> {}",
                prev_sample,
                s
            );
            prev_sample = s;
        }
    }

    #[test]
    fn loopback_jitter_limits_tighter_than_usb_mic_and_asrc_eliminates_clicks() {
        let (usb_target, usb_limit) = capture_jitter_limits(48_000, 256, false);
        let (loop_target, loop_limit) = loopback_jitter_limits(48_000, 256);
        assert!(loop_target < usb_target && loop_limit < usb_limit);
        assert!(is_software_loopback_source(
            &AudioSource::DefaultSystemLoopback
        ));
        assert!(!is_software_loopback_source(&AudioSource::DefaultInput));

        let mut q = JitterQueue::with_capacity(4_096);
        let target = 256;
        let limit = 1_024;
        let mut out_l = [0.0f32; 64];
        let mut out_r = [0.0f32; 64];
        let mut sample_idx = 0usize;
        let push_sine = |q: &mut JitterQueue, count: usize, idx: &mut usize| {
            for _ in 0..count {
                let v = (2.0 * std::f32::consts::PI * 2_000.0 * *idx as f32 / 48_000.0).sin() * 0.7;
                q.l.push_back(v);
                q.r.push_back(v);
                *idx += 1;
            }
        };
        push_sine(&mut q, target + 220, &mut sample_idx);
        let max_step = 0.7 * (2.0 * std::f32::consts::PI * 2_000.0 / 48_000.0) * 1.15;
        let mut prev: Option<f32> = None;
        for blk in 0..80 {
            push_sine(&mut q, if blk % 5 == 0 { 65 } else { 64 }, &mut sample_idx);
            q.pop_into_with_limit(&mut out_l, &mut out_r, target, limit);
            for &s in &out_l {
                if let Some(p) = prev {
                    assert!(
                        (s - p).abs() <= max_step,
                        "JitterQueue ASRC step click on fast capture: {p} -> {s}"
                    );
                }
                prev = Some(s);
            }
        }
        assert!(q.l.len() < limit);
    }

    #[test]
    fn secondary_pacer_crossfades_cleanly_to_and_from_silent() {
        let buf = 2_048;
        let block = 256;
        let target = secondary_target_padding(48_000, block, buf);
        let mut pacer = SecondaryPacer::new();
        let mut out_l = Vec::with_capacity(2_048);
        let mut out_r = Vec::with_capacity(2_048);

        let sine: Vec<f32> = (0..block)
            .map(|k| (2.0 * std::f32::consts::PI * 1_500.0 * (k + 9) as f32 / 48_000.0).sin() * 0.6)
            .collect();
        pacer.pace_block(
            &sine, &sine, target, buf, target, true, &mut out_l, &mut out_r,
        );
        assert_eq!(out_l, sine);
        let mut prev = *out_l.last().unwrap();
        assert!(prev.abs() > 0.3);

        let silence = vec![0.0f32; block];
        pacer.trigger_crossfade(64);
        pacer.pace_block(
            &silence, &silence, target, buf, target, true, &mut out_l, &mut out_r,
        );
        assert_eq!(out_l.len(), block);
        let max_fade_step = prev.abs() / 64.0 + 1e-4;
        for &s in &out_l[..64] {
            assert!((s - prev).abs() <= max_fade_step);
            prev = s;
        }
        assert!(out_l[64..].iter().all(|&s| s == 0.0));

        let cosine: Vec<f32> = (0..block)
            .map(|k| (2.0 * std::f32::consts::PI * 1_500.0 * k as f32 / 48_000.0).cos() * 0.6)
            .collect();
        pacer.trigger_crossfade(64);
        pacer.pace_block(
            &cosine, &cosine, target, buf, target, true, &mut out_l, &mut out_r,
        );
        assert_eq!(out_l.len(), block);
        assert_eq!(out_l[0], 0.0);
        prev = 0.0;
        let max_cos_step =
            0.6 * (2.0 * std::f32::consts::PI * 1_500.0 / 48_000.0) + (0.6 / 64.0) + 1e-3;
        for &s in &out_l {
            assert!((s - prev).abs() <= max_cos_step);
            prev = s;
        }
        assert_eq!(&out_l[64..], &cosine[64..]);

        pacer.read_pos = f64::NAN;
        pacer.step = f64::INFINITY;
        pacer.pace_block(
            &cosine, &cosine, target, buf, target, true, &mut out_l, &mut out_r,
        );
        assert!(!out_l.is_empty() && out_l.iter().all(|s| s.is_finite()));
    }

    #[test]
    fn primary_crossfader_ramps_smoothly_on_feed_or_target_switch() {
        let mut xf = PrimaryCrossfader::new();
        let mut l = vec![0.8f32; 128];
        let mut r = vec![-0.8f32; 128];

        xf.apply_in_place(
            PrimaryFeed::Audition,
            AuditionTarget::Monitor,
            &mut l,
            &mut r,
        );
        assert!(l[64..].iter().all(|&s| (s - 0.8).abs() < 1e-6));

        l.fill(-0.8);
        r.fill(0.8);
        xf.apply_in_place(
            PrimaryFeed::Audition,
            AuditionTarget::Stream,
            &mut l,
            &mut r,
        );
        assert!((l[0] - 0.8).abs() < 1e-6);
        assert!((r[0] + 0.8).abs() < 1e-6);
        let mut prev_l = l[0];
        for &s in &l[1..64] {
            assert!((s - prev_l).abs() <= (1.6 / 64.0) + 1e-4);
            assert!(s <= prev_l);
            prev_l = s;
        }
        assert!(l[64..].iter().all(|&s| (s + 0.8).abs() < 1e-6));
        assert!(r[64..].iter().all(|&s| (s - 0.8).abs() < 1e-6));

        l.fill(0.0);
        r.fill(0.0);
        xf.apply_in_place(PrimaryFeed::Silent, AuditionTarget::Stream, &mut l, &mut r);
        assert!((l[0] + 0.8).abs() < 1e-6);
        assert!(l[64..].iter().all(|&s| s == 0.0));

        l.fill(0.5);
        r.fill(0.5);
        xf.apply_in_place(
            PrimaryFeed::OwnMonitor,
            AuditionTarget::Stream,
            &mut l,
            &mut r,
        );
        assert_eq!(l[0], 0.0);
        assert!(l[32] > 0.2 && l[32] < 0.3);
        assert!(l[64..].iter().all(|&s| (s - 0.5).abs() < 1e-6));
    }

    #[test]
    fn jitter_queue_lazy_alloc_release_and_settled_silent() {
        let mut q = JitterQueue::empty();
        assert_eq!(q.l.capacity(), 0);
        assert_eq!(q.r.capacity(), 0);
        assert!(q.is_settled_silent());

        q.ensure_capacity(512);
        assert!(q.l.capacity() >= 512);
        assert!(q.r.capacity() >= 512);
        assert!(q.is_settled_silent());

        for _ in 0..64 {
            q.l.push_back(0.5);
            q.r.push_back(0.5);
        }
        assert!(!q.is_settled_silent());

        let mut out_l = [0.0f32; 32];
        let mut out_r = [0.0f32; 32];
        q.pop_into(&mut out_l, &mut out_r, 64);
        assert!(!q.is_settled_silent());

        q.release();
        assert_eq!(q.l.capacity(), 0);
        assert_eq!(q.r.capacity(), 0);
        assert!(q.is_settled_silent());
    }
}
