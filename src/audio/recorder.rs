//! Lock-free 1-click WAV tape recorder.
//!
//! The audio thread owns a [`RecorderTap`] and calls `push_stereo`/`push_buses`,
//! which only read an atomic flag and push into a pre-allocated `rtrb` ring: no
//! allocation, no mutex, no disk I/O. A writer thread exists only while
//! recording; it drains the ring, converts to 16-bit PCM, and patches the RIFF
//! and `data` sizes on stop so every file is a valid WAV.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rtrb::{Consumer, Producer, RingBuffer};

use crate::domain::models::{OutputBus, RecorderStatus, DEFAULT_SAMPLE_RATE};
use crate::error::{AudLinkError, Result};

/// Interleaved stereo ring capacity (~0.68 s at 48 kHz).
pub const RECORDER_RING_SAMPLES: usize = 65_536;
pub const DEFAULT_RECORDINGS_DIR: &str = ".audlink-data/recordings";

const WAV_HEADER_LEN: u64 = 44;
const WRITER_WAKE: Duration = Duration::from_millis(10);

struct Shared {
    active: AtomicBool,
    source_stream: AtomicBool,
    frames_written: AtomicU64,
    dropped_frames: AtomicU64,
}

/// Real-time side of the recorder; lives on the audio thread.
pub struct RecorderTap {
    producer: Producer<f32>,
    shared: Arc<Shared>,
}

impl RecorderTap {
    #[inline]
    pub fn is_active(&self) -> bool {
        self.shared.active.load(Ordering::Acquire)
    }

    /// Non-blocking push of one stereo frame (dropped, and counted, if the ring is full).
    #[inline]
    pub fn push_stereo(&mut self, left: f32, right: f32) {
        if self.is_active() {
            self.push_frame(left, right);
        }
    }

    /// Pushes the selected source bus block (Monitor = A1, Stream = B1). No-op while idle.
    #[inline]
    pub fn push_buses(&mut self, monitor: (&[f32], &[f32]), stream: (&[f32], &[f32])) {
        if !self.is_active() {
            return;
        }
        let (l, r) = if self.shared.source_stream.load(Ordering::Relaxed) {
            stream
        } else {
            monitor
        };
        for (a, b) in l.iter().zip(r) {
            self.push_frame(*a, *b);
        }
    }

    #[inline]
    fn push_frame(&mut self, left: f32, right: f32) {
        if self.producer.slots() >= 2 {
            let _ = self.producer.push(left);
            let _ = self.producer.push(right);
        } else {
            self.shared.dropped_frames.fetch_add(1, Ordering::Relaxed);
        }
    }
}

struct Session {
    path: String,
    handle: JoinHandle<(Consumer<f32>, io::Result<()>)>,
}

struct ControlState {
    /// Parked here while idle; moved into the writer thread while recording.
    consumer: Option<Consumer<f32>>,
    session: Option<Session>,
    source_bus: OutputBus,
    sample_rate: u32,
    last_file: Option<String>,
}

/// Control side: start/stop/status. Never touched by the audio thread.
pub struct RecorderController {
    dir: PathBuf,
    shared: Arc<Shared>,
    tap: Mutex<Option<RecorderTap>>,
    control: Mutex<ControlState>,
}

impl Default for RecorderController {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for RecorderController {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

impl RecorderController {
    pub fn new() -> Self {
        Self::with_dir(DEFAULT_RECORDINGS_DIR)
    }

    pub fn with_dir(dir: impl Into<PathBuf>) -> Self {
        let (producer, consumer) = RingBuffer::new(RECORDER_RING_SAMPLES);
        let shared = Arc::new(Shared {
            active: AtomicBool::new(false),
            source_stream: AtomicBool::new(true),
            frames_written: AtomicU64::new(0),
            dropped_frames: AtomicU64::new(0),
        });
        Self {
            dir: dir.into(),
            tap: Mutex::new(Some(RecorderTap {
                producer,
                shared: Arc::clone(&shared),
            })),
            shared,
            control: Mutex::new(ControlState {
                consumer: Some(consumer),
                session: None,
                source_bus: OutputBus::Stream,
                sample_rate: DEFAULT_SAMPLE_RATE,
                last_file: None,
            }),
        }
    }

    pub fn recordings_dir(&self) -> &Path {
        &self.dir
    }

    /// Hands the RT tap to an audio thread (control rate only).
    pub fn take_tap(&self) -> Option<RecorderTap> {
        self.tap.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    /// Returns the tap when an audio thread shuts down.
    pub fn restore_tap(&self, tap: RecorderTap) {
        *self.tap.lock().unwrap_or_else(|e| e.into_inner()) = Some(tap);
    }

    pub fn dropped_frames(&self) -> u64 {
        self.shared.dropped_frames.load(Ordering::Relaxed)
    }

    pub fn start(&self, source_bus: OutputBus, sample_rate: u32) -> Result<RecorderStatus> {
        let mut ctl = self.control.lock().unwrap_or_else(|e| e.into_inner());
        if ctl.session.is_some() {
            return Err(AudLinkError::Conflict(
                "recorder is already recording".into(),
            ));
        }
        let mut consumer = ctl
            .consumer
            .take()
            .ok_or_else(|| AudLinkError::Internal("recorder ring unavailable".into()))?;
        let sample_rate = sample_rate.max(1);
        let (path, file) = match create_wav(&self.dir, sample_rate) {
            Ok(v) => v,
            Err(err) => {
                ctl.consumer = Some(consumer);
                return Err(AudLinkError::Storage(format!(
                    "cannot create recording in `{}`: {err}",
                    self.dir.display()
                )));
            }
        };

        // Discard stale samples from a previous session before arming the tap.
        let stale = consumer.slots();
        if let Ok(chunk) = consumer.read_chunk(stale) {
            chunk.commit_all();
        }
        self.shared.frames_written.store(0, Ordering::Relaxed);
        self.shared.dropped_frames.store(0, Ordering::Relaxed);
        self.shared
            .source_stream
            .store(source_bus == OutputBus::Stream, Ordering::Relaxed);
        self.shared.active.store(true, Ordering::Release);

        let shared = Arc::clone(&self.shared);
        let spawned = std::thread::Builder::new()
            .name("audlink-recorder".into())
            .spawn(move || writer_main(consumer, file, sample_rate, &shared));
        let handle = match spawned {
            Ok(h) => h,
            Err(err) => {
                self.shared.active.store(false, Ordering::Release);
                return Err(AudLinkError::Internal(format!(
                    "cannot spawn recorder thread: {err}"
                )));
            }
        };
        ctl.session = Some(Session { path, handle });
        ctl.source_bus = source_bus;
        ctl.sample_rate = sample_rate;
        Ok(self.status_locked(&ctl))
    }

    /// Stops recording, joins the writer, and finalizes the WAV header. Idempotent.
    pub fn stop(&self) -> Result<RecorderStatus> {
        let mut ctl = self.control.lock().unwrap_or_else(|e| e.into_inner());
        let Some(session) = ctl.session.take() else {
            return Ok(self.status_locked(&ctl));
        };
        self.shared.active.store(false, Ordering::Release);
        session.handle.thread().unpark();
        let result = match session.handle.join() {
            Ok((consumer, io_result)) => {
                ctl.consumer = Some(consumer);
                io_result.map_err(|e| AudLinkError::Storage(format!("recording failed: {e}")))
            }
            Err(_) => Err(AudLinkError::Internal("recorder thread panicked".into())),
        };
        ctl.last_file = Some(session.path);
        result.map(|()| self.status_locked(&ctl))
    }

    pub fn status(&self) -> RecorderStatus {
        let ctl = self.control.lock().unwrap_or_else(|e| e.into_inner());
        self.status_locked(&ctl)
    }

    fn status_locked(&self, ctl: &ControlState) -> RecorderStatus {
        let frames = self.shared.frames_written.load(Ordering::Relaxed);
        RecorderStatus {
            is_recording: ctl.session.is_some(),
            source_bus: ctl.source_bus,
            sample_rate: ctl.sample_rate,
            elapsed_ms: frames * 1000 / u64::from(ctl.sample_rate.max(1)),
            frames_written: frames,
            active_file: ctl.session.as_ref().map(|s| s.path.clone()),
            last_file: ctl.last_file.clone(),
            recordings_dir: self.dir.display().to_string(),
        }
    }
}

fn create_wav(dir: &Path, sample_rate: u32) -> io::Result<(String, BufWriter<File>)> {
    fs::create_dir_all(dir)?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    for n in 0u32.. {
        let name = if n == 0 {
            format!("audlink-{stamp}.wav")
        } else {
            format!("audlink-{stamp}-{n}.wav")
        };
        let path = dir.join(name);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => {
                let mut out = BufWriter::new(file);
                out.write_all(&wav_header(sample_rate, 0))?;
                return Ok((path.display().to_string(), out));
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    unreachable!("u32 file suffix space exhausted")
}

/// Canonical 44-byte RIFF/WAVE header for 16-bit stereo PCM.
pub fn wav_header(sample_rate: u32, data_bytes: u32) -> [u8; 44] {
    const CHANNELS: u16 = 2;
    const BITS: u16 = 16;
    let block_align = CHANNELS * BITS / 8;
    let mut h = [0u8; 44];
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&data_bytes.saturating_add(36).to_le_bytes());
    h[8..12].copy_from_slice(b"WAVE");
    h[12..16].copy_from_slice(b"fmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&1u16.to_le_bytes()); // PCM
    h[22..24].copy_from_slice(&CHANNELS.to_le_bytes());
    h[24..28].copy_from_slice(&sample_rate.to_le_bytes());
    h[28..32].copy_from_slice(&(sample_rate * u32::from(block_align)).to_le_bytes());
    h[32..34].copy_from_slice(&block_align.to_le_bytes());
    h[34..36].copy_from_slice(&BITS.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data_bytes.to_le_bytes());
    h
}

#[inline]
fn to_pcm16(s: f32) -> i16 {
    // `as` saturates and maps NaN to 0.
    (s.clamp(-1.0, 1.0) * 32_767.0).round() as i16
}

fn writer_main(
    mut consumer: Consumer<f32>,
    mut out: BufWriter<File>,
    sample_rate: u32,
    shared: &Shared,
) -> (Consumer<f32>, io::Result<()>) {
    let mut bytes = Vec::with_capacity(RECORDER_RING_SAMPLES * 2);
    let result = (|| {
        let mut data_bytes: u64 = 0;
        loop {
            let stopping = !shared.active.load(Ordering::Acquire);
            // Whole stereo frames only; a lone left sample waits for its right partner.
            let avail = consumer.slots() & !1;
            if avail > 0 {
                if let Ok(chunk) = consumer.read_chunk(avail) {
                    let (a, b) = chunk.as_slices();
                    bytes.clear();
                    for s in a.iter().chain(b) {
                        bytes.extend_from_slice(&to_pcm16(*s).to_le_bytes());
                    }
                    chunk.commit_all();
                    out.write_all(&bytes)?;
                    data_bytes += bytes.len() as u64;
                    shared
                        .frames_written
                        .fetch_add((avail / 2) as u64, Ordering::Relaxed);
                }
            }
            if stopping {
                break;
            }
            if avail == 0 {
                std::thread::park_timeout(WRITER_WAKE);
            }
        }
        out.flush()?;
        let file = out.get_mut();
        let data = u32::try_from(data_bytes).unwrap_or(u32::MAX);
        file.seek(SeekFrom::Start(0))?;
        file.write_all(&wav_header(sample_rate, data))?;
        file.seek(SeekFrom::Start(WAV_HEADER_LEN + data_bytes))?;
        file.sync_all()
    })();
    (consumer, result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tap_is_inert_while_idle_and_writes_valid_wav() {
        let dir = tempfile::tempdir().unwrap();
        let rec = RecorderController::with_dir(dir.path().join("rec"));
        let mut tap = rec.take_tap().expect("tap");
        tap.push_stereo(0.5, 0.5); // idle: ignored
        assert!(!rec.status().is_recording);

        let st = rec.start(OutputBus::Monitor, 44_100).unwrap();
        assert!(st.is_recording && st.active_file.is_some());
        assert!(matches!(
            rec.start(OutputBus::Monitor, 44_100),
            Err(AudLinkError::Conflict(_))
        ));
        for i in 0..1_000 {
            let s = (i as f32 / 1_000.0) - 0.5;
            tap.push_stereo(s, -s);
        }
        let done = rec.stop().unwrap();
        assert!(!done.is_recording && done.active_file.is_none());
        assert_eq!(done.frames_written, 1_000);
        assert!(
            rec.control.lock().unwrap().session.is_none(),
            "writer joined"
        );

        let bytes = fs::read(done.last_file.unwrap()).unwrap();
        assert_eq!(bytes.len(), 44 + 4_000);
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(
            u32::from_le_bytes(bytes[4..8].try_into().unwrap()),
            36 + 4_000
        );
        assert_eq!(&bytes[8..12], b"WAVE");
        assert_eq!(
            u32::from_le_bytes(bytes[24..28].try_into().unwrap()),
            44_100
        );
        assert_eq!(u32::from_le_bytes(bytes[40..44].try_into().unwrap()), 4_000);
        // Second session reuses the ring (consumer returned) and is idempotent on stop.
        rec.start(OutputBus::Stream, 48_000).unwrap();
        rec.stop().unwrap();
        rec.stop().unwrap();
        rec.restore_tap(tap);
    }

    #[test]
    fn pcm16_conversion_clamps() {
        assert_eq!(to_pcm16(1.0), 32_767);
        assert_eq!(to_pcm16(-2.0), -32_767);
        assert_eq!(to_pcm16(f32::NAN), 0);
        assert_eq!(to_pcm16(0.0), 0);
    }
}
