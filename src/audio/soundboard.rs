//! Soundboard: synthesized starter pads, `.wav` loading and a lock-free voice mixer.
//!
//! Control threads load/synthesize [`Sound`]s (already resampled to the engine rate) and push
//! [`Voice`]s through an `rtrb` ring; the audio thread drains it in [`SoundboardEngine::mix_into`]
//! (`try_lock` on state only it touches) and mixes straight into the Monitor and Stream buses.
//! Sounds are also parked in a control-side keep-alive list so the audio thread never frees one.

use std::collections::HashMap;
use std::f32::consts::TAU;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use parking_lot::Mutex;
use rtrb::{Consumer, Producer, RingBuffer};

use crate::domain::models::{
    db_to_linear, MixId, RecordingFileInfo, SoundPad, DEFAULT_SAMPLE_RATE, MAX_CUSTOM_MIXES,
};
use crate::dsp::sanitize_sample;
use crate::error::{AudioristError, Result};

const MAX_VOICES: usize = 16;
const QUEUE_LEN: usize = 32;
/// Refuse WAVs that would decode to more than ~10 minutes of 48 kHz stereo.
const MAX_WAV_FRAMES: u64 = 48_000 * 600;

/// Decoded stereo audio at the engine sample rate.
pub struct Sound {
    left: Vec<f32>,
    right: Vec<f32>,
}

impl Sound {
    pub fn frames(&self) -> usize {
        self.left.len()
    }
}

struct Voice {
    sound: Arc<Sound>,
    pos: usize,
    gain: f32,
    monitor: bool,
    stream: bool,
    custom_mixes: [Option<MixId>; MAX_CUSTOM_MIXES],
    custom_count: usize,
}

struct AudioSide {
    rx: Consumer<Voice>,
    voices: [Option<Voice>; MAX_VOICES],
    seen_stop: u32,
}

/// Lock-free soundboard voice mixer shared between control threads and the audio engine.
pub struct SoundboardEngine {
    sample_rate: AtomicU32,
    stop_epoch: AtomicU32,
    active: AtomicUsize,
    tx: Mutex<Producer<Voice>>,
    audio: Mutex<AudioSide>,
    keepalive: Mutex<Vec<Arc<Sound>>>,
    cache: Mutex<HashMap<String, Arc<Sound>>>,
}

impl SoundboardEngine {
    pub fn new(sample_rate: u32) -> Self {
        let (tx, rx) = RingBuffer::new(QUEUE_LEN);
        Self {
            sample_rate: AtomicU32::new(sample_rate.max(8_000)),
            stop_epoch: AtomicU32::new(0),
            active: AtomicUsize::new(0),
            tx: Mutex::new(tx),
            audio: Mutex::new(AudioSide {
                rx,
                voices: std::array::from_fn(|_| None),
                seen_stop: 0,
            }),
            keepalive: Mutex::new(Vec::new()),
            cache: Mutex::new(HashMap::new()),
        }
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate.load(Ordering::Relaxed)
    }

    /// Adopts a new engine rate; cached sounds are dropped (they were resampled to the old one).
    pub fn set_sample_rate(&self, sample_rate: u32) {
        let sr = sample_rate.max(8_000);
        if self.sample_rate.swap(sr, Ordering::Relaxed) != sr {
            self.stop_all();
            self.cache.lock().clear();
        }
    }

    /// Number of voices currently playing (updated each audio block).
    pub fn active_voices(&self) -> usize {
        self.active.load(Ordering::Relaxed)
    }

    /// Plays a pad on its configured buses at its `volume_db`.
    pub fn trigger_pad(&self, pad: &SoundPad) -> Result<()> {
        let key = match (&pad.file_path, &pad.builtin_synth) {
            (Some(path), _) => format!("file:{path}"),
            (None, Some(synth)) => format!("synth:{synth}"),
            (None, None) => {
                return Err(AudioristError::validation(
                    "sound_pad",
                    "pad has neither a file nor a built-in sound",
                ))
            }
        };
        let cached = self.cache.lock().get(&key).cloned();
        let sound = match cached {
            Some(s) => s,
            None => {
                let sr = self.sample_rate();
                let s = Arc::new(match (&pad.file_path, &pad.builtin_synth) {
                    (Some(path), _) => load_wav(Path::new(path), sr)?,
                    (None, Some(name)) => synthesize(name, sr).ok_or_else(|| {
                        AudioristError::validation(
                            "sound_pad.builtin_synth",
                            format!("unknown built-in sound `{name}`"),
                        )
                    })?,
                    _ => unreachable!("checked above"),
                });
                self.cache.lock().insert(key, Arc::clone(&s));
                s
            }
        };
        self.push(
            sound,
            db_to_linear(pad.volume_db),
            pad.route_to_monitor,
            pad.route_to_stream,
            &pad.custom_mix_ids,
        )
    }

    /// Recorder playback preview: plays a WAV file on the Monitor bus only (never the stream).
    pub fn play_wav_file(&self, path: &Path) -> Result<()> {
        let sound = Arc::new(load_wav(path, self.sample_rate())?);
        self.push(sound, 1.0, true, false, &[])
    }

    /// Silences every voice (applied at the next audio block).
    pub fn stop_all(&self) {
        self.stop_epoch.fetch_add(1, Ordering::Release);
    }

    fn push(
        &self,
        sound: Arc<Sound>,
        gain: f32,
        monitor: bool,
        stream: bool,
        custom_mix_ids: &[MixId],
    ) -> Result<()> {
        let mut keep = self.keepalive.lock();
        keep.retain(|s| Arc::strong_count(s) > 1);
        keep.push(Arc::clone(&sound));
        drop(keep);
        let mut custom_mixes = [None; MAX_CUSTOM_MIXES];
        let mut custom_count = 0usize;
        for &id in custom_mix_ids {
            if custom_count >= MAX_CUSTOM_MIXES {
                break;
            }
            if !custom_mixes[..custom_count].contains(&Some(id)) {
                custom_mixes[custom_count] = Some(id);
                custom_count += 1;
            }
        }
        self.tx
            .lock()
            .push(Voice {
                sound,
                pos: 0,
                gain,
                monitor,
                stream,
                custom_mixes,
                custom_count,
            })
            .map_err(|_| AudioristError::AudioBackend("soundboard queue is full".into()))
    }

    /// Audio thread: adds all playing voices into the (pre-master) Monitor and Stream buses.
    pub fn mix_into(
        &self,
        monitor_l: &mut [f32],
        monitor_r: &mut [f32],
        stream_l: &mut [f32],
        stream_r: &mut [f32],
    ) {
        self.mix_into_inner(
            monitor_l,
            monitor_r,
            stream_l,
            stream_r,
            None,
            |_, _, _, _| {},
        );
    }

    /// Audio thread: adds playing voices to Monitor, Stream, and a non-doubling `Both` union buffer
    /// (scaled by the single higher effective master gain when routed to both buses).
    #[allow(clippy::too_many_arguments)]
    pub fn mix_into_with_both(
        &self,
        monitor_l: &mut [f32],
        monitor_r: &mut [f32],
        stream_l: &mut [f32],
        stream_r: &mut [f32],
        both_l: &mut [f32],
        both_r: &mut [f32],
        mon_master: f32,
        str_master: f32,
    ) {
        self.mix_into_inner(
            monitor_l,
            monitor_r,
            stream_l,
            stream_r,
            Some((both_l, both_r, mon_master, str_master)),
            |_, _, _, _| {},
        );
    }

    /// Audio thread: adds playing voices into Monitor, Stream, `Both`, and any routed Custom Mixes
    /// (such as `MicFX`) via the zero-alloc `add_custom(mix_id, frame_idx, l, r)` callback.
    #[allow(clippy::too_many_arguments)]
    pub fn mix_into_all<F>(
        &self,
        monitor_l: &mut [f32],
        monitor_r: &mut [f32],
        stream_l: &mut [f32],
        stream_r: &mut [f32],
        both_l: &mut [f32],
        both_r: &mut [f32],
        mon_master: f32,
        str_master: f32,
        add_custom: F,
    ) where
        F: FnMut(MixId, usize, f32, f32),
    {
        self.mix_into_inner(
            monitor_l,
            monitor_r,
            stream_l,
            stream_r,
            Some((both_l, both_r, mon_master, str_master)),
            add_custom,
        );
    }

    fn mix_into_inner<F>(
        &self,
        monitor_l: &mut [f32],
        monitor_r: &mut [f32],
        stream_l: &mut [f32],
        stream_r: &mut [f32],
        mut both: Option<(&mut [f32], &mut [f32], f32, f32)>,
        mut add_custom: F,
    ) where
        F: FnMut(MixId, usize, f32, f32),
    {
        let Some(mut audio) = self.audio.try_lock() else {
            return;
        };
        let audio = &mut *audio;
        let epoch = self.stop_epoch.load(Ordering::Acquire);
        if audio.seen_stop != epoch {
            audio.seen_stop = epoch;
            audio.voices.fill_with(|| None);
            while audio.rx.pop().is_ok() {}
        }
        while let Ok(voice) = audio.rx.pop() {
            if let Some(slot) = audio.voices.iter_mut().find(|v| v.is_none()) {
                *slot = Some(voice);
            }
        }
        let mut n = monitor_l
            .len()
            .min(monitor_r.len())
            .min(stream_l.len())
            .min(stream_r.len());
        if let Some((bl, br, _, _)) = both.as_ref() {
            n = n.min(bl.len()).min(br.len());
        }
        let mut live = 0;
        for slot in audio.voices.iter_mut() {
            let Some(v) = slot else { continue };
            let end = (v.pos + n).min(v.sound.frames());
            let both_gain = both.as_ref().map(|(_, _, mm, sm)| {
                let gm = if v.monitor { *mm } else { 0.0 };
                let gs = if v.stream { *sm } else { 0.0 };
                gm.max(gs)
            });
            for (j, i) in (v.pos..end).enumerate() {
                let (l, r) = (v.sound.left[i] * v.gain, v.sound.right[i] * v.gain);
                if v.monitor {
                    monitor_l[j] += l;
                    monitor_r[j] += r;
                }
                if v.stream {
                    stream_l[j] += l;
                    stream_r[j] += r;
                }
                if let (Some((bl, br, _, _)), Some(bg)) = (both.as_mut(), both_gain) {
                    if bg > 0.0 {
                        bl[j] += l * bg;
                        br[j] += r * bg;
                    }
                }
                for mix_id in v.custom_mixes[..v.custom_count].iter().flatten() {
                    add_custom(*mix_id, j, l, r);
                }
            }
            v.pos = end;
            if v.pos >= v.sound.frames() {
                *slot = None;
            } else {
                live += 1;
            }
        }
        self.active.store(live, Ordering::Relaxed);
    }
}

// ---------------------------------------------------------------------------------------------
// Synthesized starter sounds
// ---------------------------------------------------------------------------------------------

/// Deterministic white noise in `[-1, 1]` (xorshift32).
struct Noise(u32);

impl Noise {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 as f32 / u32::MAX as f32) * 2.0 - 1.0
    }
}

fn render(sr: u32, secs: f32, mut f: impl FnMut(f32) -> f32) -> Sound {
    let n = (secs * sr as f32) as usize;
    let mut mono: Vec<f32> = (0..n).map(|i| f(i as f32 / sr as f32)).collect();
    let peak = mono.iter().fold(0.0f32, |p, s| p.max(s.abs())).max(1e-6);
    mono.iter_mut().for_each(|s| *s = *s / peak * 0.9);
    Sound {
        right: mono.clone(),
        left: mono,
    }
}

fn tone(t: f32, hz: f32) -> f32 {
    (TAU * hz * t).sin()
}

/// Synthesizes one of the `BUILTIN_SYNTHS` at `sr`; `None` for an unknown name.
pub fn synthesize(name: &str, sr: u32) -> Option<Sound> {
    Some(match name {
        "chime" => render(sr, 1.4, |t| {
            [(880.0, 1.0), (1320.0, 0.5), (1760.0, 0.3)]
                .iter()
                .map(|(hz, a)| a * tone(t, *hz) * (-3.5 * t * (1.0 + hz / 880.0)).exp())
                .sum::<f32>()
                * (t / 0.004).min(1.0)
        }),
        "notification" => render(sr, 0.55, |t| {
            let (hz, lt) = if t < 0.2 {
                (660.0, t)
            } else {
                (880.0, t - 0.2)
            };
            tone(t, hz) * (-7.0 * lt).exp() * (lt / 0.003).min(1.0)
        }),
        "airhorn" => render(sr, 1.1, |t| {
            let vib = 1.0 + 0.006 * tone(t, 6.0);
            let env = (t / 0.03).min(1.0) * ((1.1 - t) / 0.12).clamp(0.0, 1.0);
            [(440.0, 1.0), (554.4, 0.8), (659.3, 0.6)]
                .iter()
                .map(|(hz, a)| {
                    (1..=6)
                        .map(|h| tone(t, hz * vib * h as f32) / h as f32)
                        .sum::<f32>()
                        * a
                })
                .sum::<f32>()
                * env
        }),
        "rimshot" => {
            let mut noise = Noise(0x1234_5678);
            render(sr, 0.9, move |t| {
                let hit = |start: f32, hz: f32, decay: f32| {
                    let lt = t - start;
                    if lt < 0.0 {
                        0.0
                    } else {
                        tone(lt, hz * (1.0 + 1.5 * (-30.0 * lt).exp())) * (-decay * lt).exp()
                    }
                };
                let crash = if t >= 0.3 {
                    noise.next() * (-6.0 * (t - 0.3)).exp() * 0.6
                } else {
                    0.0
                };
                hit(0.0, 180.0, 25.0) + hit(0.15, 140.0, 25.0) + crash
            })
        }
        "success" => render(sr, 0.7, |t| {
            [523.25, 659.25, 783.99, 1046.5]
                .iter()
                .enumerate()
                .map(|(i, hz)| {
                    let lt = t - i as f32 * 0.09;
                    if lt < 0.0 {
                        0.0
                    } else {
                        (tone(lt, *hz) + 0.3 * tone(lt, hz * 2.0))
                            * (-5.0 * lt).exp()
                            * (lt / 0.003).min(1.0)
                    }
                })
                .sum::<f32>()
        }),
        "soft_whoosh" => {
            let (mut noise, mut lp) = (Noise(0x9E37_79B9), 0.0f32);
            render(sr, 0.9, move |t| {
                let u = t / 0.9;
                let coeff = 0.02 + 0.3 * (std::f32::consts::PI * u).sin();
                lp += coeff * (noise.next() - lp);
                lp * (std::f32::consts::PI * u).sin().powi(2)
            })
        }
        _ => return None,
    })
}

// ---------------------------------------------------------------------------------------------
// WAV reading
// ---------------------------------------------------------------------------------------------

struct WavFormat {
    float: bool,
    channels: u16,
    sample_rate: u32,
    bits: u16,
    data_start: u64,
    data_len: u64,
}

impl WavFormat {
    fn frame_bytes(&self) -> u64 {
        u64::from(self.channels) * u64::from(self.bits / 8)
    }
    fn frames(&self) -> u64 {
        self.data_len / self.frame_bytes().max(1)
    }
}

fn bad_wav(path: &Path, msg: &str) -> AudioristError {
    AudioristError::validation("wav", format!("{}: {msg}", path.display()))
}

/// Walks RIFF chunks up to the `data` chunk (whose length is clamped to the real file size, so
/// a file whose header was never patched still plays).
fn read_wav_format(file: &mut File, path: &Path) -> Result<WavFormat> {
    let io = |e: std::io::Error| bad_wav(path, &e.to_string());
    let file_len = file.metadata().map_err(io)?.len();
    let mut head = [0u8; 12];
    file.read_exact(&mut head).map_err(io)?;
    if &head[0..4] != b"RIFF" || &head[8..12] != b"WAVE" {
        return Err(bad_wav(path, "not a RIFF/WAVE file"));
    }
    let mut fmt: Option<(bool, u16, u32, u16)> = None;
    loop {
        let mut ch = [0u8; 8];
        if file.read_exact(&mut ch).is_err() {
            return Err(bad_wav(path, "no data chunk"));
        }
        let size = u64::from(u32::from_le_bytes([ch[4], ch[5], ch[6], ch[7]]));
        let start = file.stream_position().map_err(io)?;
        match &ch[0..4] {
            b"fmt " if size >= 16 => {
                let mut b = [0u8; 40];
                let take = size.min(40) as usize;
                file.read_exact(&mut b[..take]).map_err(io)?;
                let mut tag = u16::from_le_bytes([b[0], b[1]]);
                if tag == 0xFFFE && take >= 26 {
                    tag = u16::from_le_bytes([b[24], b[25]]); // extensible sub-format
                }
                fmt = Some((
                    tag == 3,
                    u16::from_le_bytes([b[2], b[3]]),
                    u32::from_le_bytes([b[4], b[5], b[6], b[7]]),
                    u16::from_le_bytes([b[14], b[15]]),
                ));
                if tag != 1 && tag != 3 {
                    return Err(bad_wav(path, "only PCM and float WAV are supported"));
                }
            }
            b"data" => {
                let (float, channels, sample_rate, bits) =
                    fmt.ok_or_else(|| bad_wav(path, "data chunk before fmt chunk"))?;
                if channels == 0 || sample_rate == 0 {
                    return Err(bad_wav(path, "invalid channel count or sample rate"));
                }
                if !matches!((float, bits), (false, 16 | 24) | (true, 32)) {
                    return Err(bad_wav(path, "supported: 16/24-bit PCM, 32-bit float"));
                }
                return Ok(WavFormat {
                    float,
                    channels,
                    sample_rate,
                    bits,
                    data_start: start,
                    data_len: size.min(file_len.saturating_sub(start)),
                });
            }
            _ => {}
        }
        file.seek(SeekFrom::Start(start + size + (size & 1)))
            .map_err(io)?;
    }
}

/// Loads a 16/24-bit PCM or 32-bit float WAV (mono/stereo) resampled to `target_sr`.
pub fn load_wav(path: &Path, target_sr: u32) -> Result<Sound> {
    let mut file = File::open(path).map_err(|e| bad_wav(path, &e.to_string()))?;
    let f = read_wav_format(&mut file, path)?;
    if f.frames() > MAX_WAV_FRAMES * u64::from(f.sample_rate.max(1)) / 48_000 {
        return Err(bad_wav(path, "file is too long for a soundboard pad"));
    }
    file.seek(SeekFrom::Start(f.data_start))
        .map_err(|e| bad_wav(path, &e.to_string()))?;
    let mut data = vec![0u8; (f.frames() * f.frame_bytes()) as usize];
    file.read_exact(&mut data)
        .map_err(|e| bad_wav(path, &e.to_string()))?;

    let bytes = usize::from(f.bits / 8);
    let sample = |b: &[u8]| -> f32 {
        let v = match (f.float, bytes) {
            (true, _) => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            (false, 2) => f32::from(i16::from_le_bytes([b[0], b[1]])) / 32_768.0,
            _ => (i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8) as f32 / 8_388_608.0,
        };
        sanitize_sample(v)
    };
    let (mut left, mut right) = (Vec::new(), Vec::new());
    for frame in data.chunks_exact(bytes * usize::from(f.channels)) {
        let l = sample(&frame[..bytes]);
        left.push(l);
        right.push(if f.channels > 1 {
            sample(&frame[bytes..2 * bytes])
        } else {
            l
        });
    }
    if f.sample_rate != target_sr {
        left = resample(&left, f.sample_rate, target_sr);
        right = resample(&right, f.sample_rate, target_sr);
    }
    Ok(Sound { left, right })
}

fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    let step = f64::from(from) / f64::from(to);
    let out_len = (input.len() as f64 / step) as usize;
    (0..out_len)
        .map(|i| {
            let pos = i as f64 * step;
            let idx = pos as usize;
            let frac = (pos - idx as f64) as f32;
            let a = input[idx];
            let b = input.get(idx + 1).copied().unwrap_or(a);
            a + (b - a) * frac
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Recordings on disk
// ---------------------------------------------------------------------------------------------

/// Lists `*.wav` files in `dir`, newest first. A missing directory is an empty list.
pub fn list_recordings(dir: &Path) -> Vec<RecordingFileInfo> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<RecordingFileInfo> = entries
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            if !path.extension()?.eq_ignore_ascii_case("wav") {
                return None;
            }
            let meta = e.metadata().ok().filter(|m| m.is_file())?;
            let duration_ms = File::open(&path)
                .ok()
                .and_then(|mut f| read_wav_format(&mut f, &path).ok())
                .map_or(0, |f| f.frames() * 1000 / u64::from(f.sample_rate.max(1)));
            Some(RecordingFileInfo {
                file_name: e.file_name().to_string_lossy().into_owned(),
                path: path.display().to_string(),
                size_bytes: meta.len(),
                duration_ms,
                modified_epoch_secs: meta
                    .modified()
                    .ok()
                    .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_secs()),
            })
        })
        .collect();
    out.sort_by(|a, b| {
        (b.modified_epoch_secs, &b.file_name).cmp(&(a.modified_epoch_secs, &a.file_name))
    });
    out
}

/// Resolves a bare recording file name inside `dir` (rejects separators / traversal / non-wav).
pub fn recording_path(dir: &Path, file_name: &str) -> Result<std::path::PathBuf> {
    let plain = !file_name.is_empty()
        && file_name.len() <= 255
        && !file_name.contains(['/', '\\', ':'])
        && file_name != ".."
        && file_name.to_ascii_lowercase().ends_with(".wav");
    if !plain {
        return Err(AudioristError::validation(
            "file_name",
            "must be a plain `.wav` file name",
        ));
    }
    let path = dir.join(file_name);
    if path.is_file() {
        Ok(path)
    } else {
        Err(AudioristError::not_found("recording", file_name))
    }
}

/// Deletes one recording from `dir`.
pub fn delete_recording(dir: &Path, file_name: &str) -> Result<()> {
    fs::remove_file(recording_path(dir, file_name)?)
        .map_err(|e| AudioristError::Storage(format!("cannot delete {file_name}: {e}")))
}

impl Default for SoundboardEngine {
    fn default() -> Self {
        Self::new(DEFAULT_SAMPLE_RATE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_builtin_synth_is_finite_and_audible() {
        for (name, ..) in crate::domain::models::BUILTIN_SYNTHS {
            let s = synthesize(name, 48_000).unwrap();
            assert!(s.frames() > 4_000, "{name}");
            let peak = s.left.iter().fold(0.0f32, |p, x| p.max(x.abs()));
            assert!(
                s.left.iter().all(|x| x.is_finite()) && (0.5..=0.95).contains(&peak),
                "{name} peak {peak}"
            );
        }
        assert!(synthesize("nope", 48_000).is_none());
    }

    #[test]
    fn recording_names_reject_traversal() {
        let dir = Path::new(".");
        for bad in ["", "..", "../x.wav", "a\\b.wav", "c:x.wav", "x.txt"] {
            assert!(recording_path(dir, bad).is_err(), "{bad}");
        }
    }
}
