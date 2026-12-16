//! Non-blocking shared-mode capture streams: microphones, render-endpoint loopback,
//! and Windows 10 2004+ per-process loopback (`AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK`).
//!
//! All three share one read path; open them on a COM MTA thread (the audio worker).

use std::collections::VecDeque;

use wasapi::{
    AudioCaptureClient, AudioClient, Device, Direction, Handle, SampleType, StreamMode,
    WasapiError, WaveFormat,
};

/// Minimum queue cap per channel (~100 ms at 48 kHz); scaled with sample rate
/// so 96/192 kHz streams keep >= 500 ms before emergency overflow draining.
const MIN_QUEUED_FRAMES: usize = 4_800;

/// Process loopback is a capture stream on a virtual device.
pub type ProcessLoopbackCapture = CaptureStream;

pub struct CaptureStream {
    client: AudioClient,
    capture: AudioCaptureClient,
    /// Process loopback must run event-driven; the handle only has to stay alive.
    _event: Option<Handle>,
    channels: usize,
    max_queued_frames: usize,
    bytes: Vec<u8>,
}

fn float_format(sample_rate: u32, channels: u16) -> WaveFormat {
    WaveFormat::new(
        32,
        32,
        SampleType::Float,
        sample_rate.max(1) as usize,
        channels as usize,
        None,
    )
}

/// Picks the channel-count probe order for shared capture streams.
/// Native 1-channel mics (laptop Realtek/AMD arrays & TRRS IEM inline mics) open directly
/// as mono first to avoid Windows APO stereo-upmix stutter; everything else probes stereo first.
pub(crate) fn preferred_capture_channel_order(native_channels: Option<u16>) -> [u16; 2] {
    match native_channels {
        Some(1) => [1, 2],
        Some(n) if n > 2 => [2, n],
        _ => [2, 1],
    }
}

/// Minimum shared-mode capture WASAPI ring buffer (~60 ms) drained non-blocking on each wake.
const CAPTURE_RING_MIN_HNS: i64 = 600_000;

impl CaptureStream {
    /// Captures `pid` and its child processes (e.g. a browser's audio service).
    pub fn open_include_process(pid: u32, sample_rate: u32) -> Result<Self, WasapiError> {
        Self::open_process(pid, true, sample_rate)
    }

    /// Captures everything the system plays except this process tree, so our own
    /// monitor output never feeds back into a "System" channel.
    pub fn open_exclude_self(sample_rate: u32) -> Result<Self, WasapiError> {
        Self::open_process(std::process::id(), false, sample_rate)
    }

    fn open_process(pid: u32, include_tree: bool, sample_rate: u32) -> Result<Self, WasapiError> {
        let client = AudioClient::new_application_loopback_client(pid, include_tree)?;
        // Per the WASAPI sample: events + autoconvert, engine-chosen buffer size.
        let mode = StreamMode::EventsShared {
            autoconvert: true,
            buffer_duration_hns: 0,
        };
        Self::start(client, &float_format(sample_rate, 2), mode, true)
    }

    /// Opens a capture endpoint, or a render endpoint's loopback. Native mono mics (such as
    /// laptop Realtek/AMD inline IEM mics) open directly in 1-channel float so `read_stereo_into`
    /// duplicates ch0 cleanly with zero APO upmix overhead; stereo/multi-ch try stereo first.
    pub fn open_device(
        device: &Device,
        sample_rate: u32,
        buffer_hns: i64,
    ) -> Result<Self, WasapiError> {
        let mode = StreamMode::PollingShared {
            autoconvert: true,
            buffer_duration_hns: buffer_hns.max(CAPTURE_RING_MIN_HNS),
        };
        let native_channels = device.get_device_format().ok().map(|f| f.get_nchannels());
        let order = preferred_capture_channel_order(native_channels);
        let first = Self::start(
            device.get_iaudioclient()?,
            &float_format(sample_rate, order[0]),
            mode,
            false,
        );
        if first.is_ok() || order[1] == 0 || order[1] == order[0] {
            return first;
        }
        Self::start(
            device.get_iaudioclient()?,
            &float_format(sample_rate, order[1]),
            mode,
            false,
        )
    }

    fn start(
        mut client: AudioClient,
        format: &WaveFormat,
        mode: StreamMode,
        events: bool,
    ) -> Result<Self, WasapiError> {
        client.initialize_client(format, Direction::Capture, mode, None)?;
        let event = if events {
            Some(client.set_get_eventhandle()?)
        } else {
            None
        };
        let capture = client.get_audiocaptureclient()?;
        client.start_stream()?;
        let channels = usize::from(format.get_nchannels().max(1));
        let sr = (format.get_samplespersec() as usize).max(1);
        let max_queued_frames = (sr / 2).max(MIN_QUEUED_FRAMES);
        Ok(Self {
            client,
            capture,
            _event: event,
            channels,
            max_queued_frames,
            // 100 ms at stream sample rate; only grows if the engine hands out a bigger packet.
            bytes: vec![0; (sr / 10).max(4_800) * channels * 4],
        })
    }

    /// Drains every pending packet without blocking and appends L/R samples
    /// (mono duplicated, channels past 2 ignored). Returns frames read. An error
    /// means the stream is gone (process exited, `AUDCLNT_E_DEVICE_INVALIDATED`)
    /// and the caller should drop and reopen it; nothing here panics.
    pub fn read_stereo_into(
        &mut self,
        out_l: &mut VecDeque<f32>,
        out_r: &mut VecDeque<f32>,
    ) -> Result<usize, WasapiError> {
        let stride = self.channels * 4;
        let mut total = 0;
        while let Some(n) = self.capture.get_next_packet_size()?.filter(|&n| n > 0) {
            let need = (n as usize).saturating_mul(stride);
            if self.bytes.len() < need {
                self.bytes.resize(need, 0);
            }
            let (got, info) = self.capture.read_from_device(&mut self.bytes[..need])?;
            let got = got as usize;
            if info.flags.silent {
                // WASAPI specifies buffer contents are undefined when SILENT is set.
                for _ in 0..got {
                    out_l.push_back(0.0);
                    out_r.push_back(0.0);
                }
                total += got;
            } else {
                let sample = |f: &[u8], at: usize| {
                    f32::from_le_bytes([f[at], f[at + 1], f[at + 2], f[at + 3]])
                };
                let safe_bytes = got.saturating_mul(stride).min(self.bytes.len());
                for frame in self.bytes[..safe_bytes].chunks_exact(stride) {
                    let l = sample(frame, 0);
                    out_l.push_back(l);
                    out_r.push_back(if self.channels > 1 {
                        sample(frame, 4)
                    } else {
                        l
                    });
                }
                total += safe_bytes / stride;
            }
        }
        if out_l.len() > self.max_queued_frames {
            let drop = out_l.len() - self.max_queued_frames / 2;
            out_l.drain(..drop);
            out_r.drain(..drop.min(out_r.len()));
        }
        Ok(total)
    }
}

impl Drop for CaptureStream {
    fn drop(&mut self) {
        let _ = self.client.stop_stream();
    }
}

#[cfg(test)]
mod tests {
    use super::preferred_capture_channel_order;

    #[test]
    fn native_mono_mic_prefers_mono_capture_before_stereo() {
        assert_eq!(preferred_capture_channel_order(Some(1)), [1, 2]);
        assert_eq!(preferred_capture_channel_order(Some(2)), [2, 1]);
        assert_eq!(preferred_capture_channel_order(Some(4)), [2, 4]);
        assert_eq!(preferred_capture_channel_order(None), [2, 1]);
    }
}
