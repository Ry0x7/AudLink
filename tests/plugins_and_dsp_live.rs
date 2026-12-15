//! Wave 5B live verification: 8-band EQ, RNNoise, split-band de-esser, soundboard + WAV
//! roundtrip, system module (settings / icons / startup / tray) and real installed
//! VST3 + VST2 plugins scanned and driven with real audio buffers.
//!
//! Run with `cargo test -j 2 --test plugins_and_dsp_live -- --nocapture` to see the numbers.

use std::f32::consts::TAU;
use std::path::Path;
use std::time::Duration;

use audiorist::audio::recorder::RecorderController;
use audiorist::audio::soundboard::load_wav;
use audiorist::audio::{list_recordings, SoundboardEngine};
use audiorist::domain::models::{
    DeEsserConfig, DspChainConfig, NoiseSuppressionConfig, OutputBus, PluginDescriptor,
    PluginFormat, SoundPad, EQ_BAND_COUNT,
};
use audiorist::dsp::noise_suppressor::FRAME_SIZE;
use audiorist::dsp::{evaluate_eq_response_db, ChannelDspProcessor, DeEsser, NoiseSuppressor};
use audiorist::plugins::{load_plugin, scan_plugins};
use audiorist::system::settings::{
    default_settings_path, load_settings, save_settings, UserSettings,
};

const SR: u32 = 48_000;

fn sine(freq: f32, amp: f32, n: usize) -> Vec<f32> {
    (0..n)
        .map(|i| amp * (TAU * freq * i as f32 / SR as f32).sin())
        .collect()
}

fn rms(x: &[f32]) -> f32 {
    (x.iter().map(|s| s * s).sum::<f32>() / x.len().max(1) as f32).sqrt()
}

fn db(ratio: f32) -> f32 {
    20.0 * ratio.max(1e-9).log10()
}

/// Deterministic white noise in `[-amp, amp]` (xorshift32).
fn white_noise(amp: f32, n: usize) -> Vec<f32> {
    let mut s = 0x2545_F491_u32;
    (0..n)
        .map(|_| {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            ((s as f32 / u32::MAX as f32) * 2.0 - 1.0) * amp
        })
        .collect()
}

// ------------------------------------------------------------------ 8-band EQ

#[test]
fn eq_8_band_response_matches_boost_and_cut_at_band_centers() {
    let mut cfg = DspChainConfig::default();
    cfg.eq.enabled = true;
    assert_eq!(cfg.eq.bands.len(), EQ_BAND_COUNT);
    let flat = |f| evaluate_eq_response_db(&cfg.eq, SR, f);
    assert!(flat(1_000.0).abs() < 1e-3, "flat EQ must be 0 dB");

    // +6 dB peak at 800 Hz, -9 dB peak at 4 kHz.
    cfg.eq.bands[3].gain_db = 6.0;
    cfg.eq.bands[5].gain_db = -9.0;
    let at = |f| evaluate_eq_response_db(&cfg.eq, SR, f);
    let (boost, cut) = (at(cfg.eq.bands[3].freq_hz), at(cfg.eq.bands[5].freq_hz));
    println!("EQ 800 Hz boost = {boost:.2} dB (want +6), 4 kHz cut = {cut:.2} dB (want -9)");
    assert!((boost - 6.0).abs() < 0.6, "boost {boost}");
    assert!((cut + 9.0).abs() < 0.6, "cut {cut}");
    // Far from both bands the curve returns to ~0 dB.
    assert!(at(30.0).abs() < 1.0 && at(16_000.0).abs() < 1.5);

    // Disabled EQ is always 0 dB.
    cfg.eq.enabled = false;
    assert_eq!(evaluate_eq_response_db(&cfg.eq, SR, 800.0), 0.0);

    // The analytic curve agrees with the real-time chain on a 800 Hz sine.
    cfg.eq.enabled = true;
    let mut chain = ChannelDspProcessor::with_config(SR, &cfg);
    let input = sine(800.0, 0.25, 24_000);
    let (mut l, mut r) = (input.clone(), input.clone());
    chain.process_block(&mut l, &mut r);
    let measured = db(rms(&l[12_000..]) / rms(&input[12_000..]));
    println!("EQ chain measured gain at 800 Hz = {measured:.2} dB");
    assert!(
        (measured - boost).abs() < 0.5,
        "measured {measured} vs {boost}"
    );
}

#[test]
fn eq_chain_stereo_is_finite_with_extreme_settings_and_hostile_input() {
    let mut cfg = DspChainConfig::default();
    cfg.eq.enabled = true;
    cfg.eq.high_pass.enabled = true;
    for (i, b) in cfg.eq.bands.iter_mut().enumerate() {
        b.gain_db = if i % 2 == 0 { 18.0 } else { -18.0 };
        b.q = 8.0;
    }
    let mut chain = ChannelDspProcessor::with_config(SR, &cfg);
    let mut l = white_noise(0.5, 4_096);
    let mut r = sine(1_000.0, 0.5, 4_096);
    l[10] = f32::NAN;
    r[20] = f32::INFINITY;
    r[30] = f32::NEG_INFINITY;
    chain.process_block(&mut l, &mut r);
    assert!(l.iter().chain(&r).all(|s| s.is_finite()));
}

// --------------------------------------------------------------------- RNNoise

fn run_denoiser(input: &[f32], block: usize) -> Vec<f32> {
    let mut ns = NoiseSuppressor::new(SR);
    ns.set_config(&NoiseSuppressionConfig {
        enabled: true,
        strength: 1.0,
    });
    assert!(ns.is_active());
    let mut out = input.to_vec();
    for chunk in out.chunks_mut(block) {
        let mut right = chunk.to_vec();
        ns.process_block(chunk, &mut right);
        assert!(right.iter().all(|s| s.is_finite()));
    }
    out
}

#[test]
fn rnnoise_frames_480_samples_regardless_of_callback_block_size() {
    assert_eq!(FRAME_SIZE, 480);
    // 30_720 = lcm(128, 256, 480, 512, 1024) * 2, so every block size tiles it exactly.
    let input = white_noise(0.2, 30_720);
    let reference = run_denoiser(&input, 480);
    assert!(reference.iter().all(|s| s.is_finite()));
    for block in [128, 256, 480, 512, 1024] {
        let out = run_denoiser(&input, block);
        let max_diff = out
            .iter()
            .zip(&reference)
            .fold(0.0f32, |m, (a, b)| m.max((a - b).abs()));
        println!("RNNoise block {block:>4}: max |diff| vs 480-block = {max_diff:e}");
        assert!(max_diff < 1e-6, "block {block} diverged by {max_diff}");
    }
}

#[test]
fn rnnoise_attenuates_broadband_white_noise() {
    // Realistic mic hiss (~ -35 dBFS RMS). RNNoise's VAD gate is level-dependent on synthetic
    // white noise (louder noise can be mistaken for speech), so we test at a hiss-like level.
    let input = white_noise(0.03, 96_000);
    let out = run_denoiser(&input, 256);
    // Skip 1 s of network warm-up + latency.
    let atten = db(rms(&out[48_000..]) / rms(&input[48_000..]));
    println!("RNNoise white-noise attenuation = {atten:.1} dB");
    assert!(out.iter().all(|s| s.is_finite()));
    assert!(
        atten < -10.0,
        "expected >10 dB attenuation, got {atten:.1} dB"
    );
}

#[test]
fn rnnoise_is_inactive_off_48khz_and_passes_through() {
    let mut ns = NoiseSuppressor::new(44_100);
    ns.set_config(&NoiseSuppressionConfig {
        enabled: true,
        strength: 1.0,
    });
    assert!(!ns.is_active());
    let input = white_noise(0.2, 1_024);
    let (mut l, mut r) = (input.clone(), input.clone());
    ns.process_block(&mut l, &mut r);
    assert_eq!(l, input);
}

// ------------------------------------------------------------------- De-esser

fn deess_gain_db(freq: f32) -> f32 {
    let mut de = DeEsser::new(SR);
    de.set_config(
        &DeEsserConfig {
            enabled: true,
            freq_hz: 6_500.0,
            threshold_db: -40.0,
            range_db: 12.0,
        },
        SR,
    );
    let input = sine(freq, 0.5, 24_000);
    let out: Vec<f32> = input.iter().map(|x| de.process_sample(*x, *x).0).collect();
    assert!(out.iter().all(|s| s.is_finite()));
    db(rms(&out[12_000..]) / rms(&input[12_000..]))
}

#[test]
fn de_esser_attenuates_6k5_sibilance_far_more_than_300hz_fundamental() {
    let (sibilant, fundamental) = (deess_gain_db(6_500.0), deess_gain_db(300.0));
    println!("De-esser: 6.5 kHz = {sibilant:.2} dB, 300 Hz = {fundamental:.2} dB");
    assert!(fundamental > -0.5, "fundamental must pass: {fundamental}");
    assert!(sibilant < -4.0, "sibilance must duck: {sibilant}");
    assert!(sibilant < fundamental - 3.5);
}

// ------------------------------------------------------- Soundboard + WAV I/O

fn mix_block(engine: &SoundboardEngine, n: usize) -> [Vec<f32>; 4] {
    let mut bufs: [Vec<f32>; 4] = std::array::from_fn(|_| vec![0.0; n]);
    let [ml, mr, sl, sr] = &mut bufs;
    engine.mix_into(ml, mr, sl, sr);
    bufs
}

#[test]
fn soundboard_default_pads_mix_audible_finite_stereo_into_both_buses() {
    let engine = SoundboardEngine::new(SR);
    let pads = SoundPad::builtin_pads();
    assert_eq!(pads.len(), 6);
    for pad in &pads {
        engine.trigger_pad(pad).unwrap();
        let [ml, mr, sl, sr] = mix_block(&engine, 4_800);
        let peak = ml
            .iter()
            .chain(&mr)
            .chain(&sl)
            .chain(&sr)
            .fold(0.0f32, |p, s| p.max(s.abs()));
        println!(
            "pad {:<14} peak = {peak:.3}, voices = {}",
            pad.name,
            engine.active_voices()
        );
        assert!([&ml, &mr, &sl, &sr]
            .iter()
            .all(|b| b.iter().all(|s| s.is_finite())));
        assert!(
            rms(&ml) > 1e-3 && rms(&mr) > 1e-3,
            "{} silent on monitor",
            pad.name
        );
        assert!(
            rms(&sl) > 1e-3 && rms(&sr) > 1e-3,
            "{} silent on stream",
            pad.name
        );
        engine.stop_all();
        let [ml, ..] = mix_block(&engine, 480);
        assert!(ml.iter().all(|s| *s == 0.0), "stop_all must silence voices");
    }
}

fn write_stereo_tone_recording(dir: &Path, frames: usize) -> std::path::PathBuf {
    let rec = RecorderController::with_dir(dir);
    let mut tap = rec.take_tap().expect("tap");
    rec.start(OutputBus::Stream, SR).unwrap();
    let tone = sine(440.0, 0.5, frames);
    for chunk in tone.chunks(480) {
        for s in chunk {
            tap.push_stereo(*s, -*s);
        }
        // Real-time pacing keeps the 0.68 s ring from overflowing.
        std::thread::sleep(Duration::from_millis(2));
    }
    std::thread::sleep(Duration::from_millis(50));
    let status = rec.stop().unwrap();
    assert_eq!(rec.dropped_frames(), 0);
    assert_eq!(status.frames_written, frames as u64);
    rec.restore_tap(tap);
    status.last_file.expect("recording path").into()
}

#[test]
fn wav_recording_write_and_soundboard_playback_roundtrip() {
    let tmp = tempfile::tempdir().unwrap();
    let frames = 24_000; // 0.5 s
    let path = write_stereo_tone_recording(tmp.path(), frames);

    let listed = list_recordings(tmp.path());
    assert_eq!(listed.len(), 1);
    assert_eq!(
        listed[0].file_name,
        path.file_name().unwrap().to_string_lossy()
    );
    assert_eq!(listed[0].duration_ms, 500);
    assert_eq!(listed[0].size_bytes, 44 + frames as u64 * 4);

    let sound = load_wav(&path, SR).unwrap();
    assert_eq!(sound.frames(), frames);

    // Recorder preview plays on the Monitor bus only.
    let engine = SoundboardEngine::new(SR);
    engine.play_wav_file(&path).unwrap();
    let [ml, mr, sl, sr] = mix_block(&engine, 4_800);
    println!(
        "WAV roundtrip: {} frames, monitor rms L/R = {:.3}/{:.3}, stream rms = {:.3}",
        sound.frames(),
        rms(&ml),
        rms(&mr),
        rms(&sl)
    );
    assert!(
        (rms(&ml) - 0.354).abs() < 0.02,
        "monitor L rms {}",
        rms(&ml)
    );
    assert!((rms(&mr) - 0.354).abs() < 0.02);
    assert!(sl.iter().chain(&sr).all(|s| *s == 0.0));
    // R was written inverted: sample-accurate within 16-bit quantisation.
    assert!(ml.iter().zip(&mr).all(|(l, r)| (l + r).abs() < 1e-3));
}

// --------------------------------------------------------------- System module

#[test]
fn settings_atomic_save_load_roundtrip_defaults_and_corruption() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("nested").join("settings.json");

    assert_eq!(
        load_settings(&path).unwrap(),
        UserSettings::default(),
        "missing = defaults"
    );

    let settings = UserSettings {
        launch_at_startup: true,
        pro_mode: true,
        recordings_dir: Some("D:\\Recs".into()),
        vst_scan_paths: vec!["D:\\VST3".into(), "E:\\More".into()],
        sample_rate: 44_100,
        buffer_frames: 128,
        exclusive_mode: true,
        ..UserSettings::default()
    };
    save_settings(&path, &settings).unwrap();
    assert_eq!(load_settings(&path).unwrap(), settings);
    assert!(
        !path.with_extension("json.tmp").exists(),
        "temp file must be renamed away"
    );

    // Partial / older files fill the rest from serde defaults.
    std::fs::write(&path, r#"{"mini_mode": true}"#).unwrap();
    let partial = load_settings(&path).unwrap();
    assert!(partial.mini_mode && partial.sample_rate == 48_000 && partial.dark_theme);

    std::fs::write(&path, "{ not json").unwrap();
    assert!(load_settings(&path).is_err());

    let default_path = default_settings_path();
    assert!(default_path.ends_with("settings.json"));
    println!("default settings path = {}", default_path.display());
}

#[cfg(windows)]
#[test]
fn extracts_real_64x64_bgra_icon_from_system_exe() {
    use audiorist::system::app_icons::{extract_exe_icon_bgra, ICON_SIZE};
    let exe = [
        "C:\\Windows\\System32\\notepad.exe",
        "C:\\Windows\\explorer.exe",
    ]
    .into_iter()
    .find(|p| Path::new(p).exists())
    .expect("a system exe");
    let icon = extract_exe_icon_bgra(exe).expect("icon extracted");
    let opaque = icon
        .bgra
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[3] > 0)
        .count();
    let distinct: std::collections::HashSet<_> = icon
        .bgra
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| [p[0], p[1], p[2]])
        .collect();
    println!(
        "icon {exe}: {}x{}, {} bytes, {opaque}/4096 visible px, {} distinct colours",
        icon.width,
        icon.height,
        icon.bgra.len(),
        distinct.len()
    );
    assert_eq!((icon.width, icon.height), (ICON_SIZE, ICON_SIZE));
    assert_eq!(icon.bgra.len(), (ICON_SIZE * ICON_SIZE * 4) as usize);
    assert!(opaque > 128 && distinct.len() > 3, "icon looks empty");

    // Cached (case-insensitive key) and failures are cached as None.
    let again = extract_exe_icon_bgra(exe.to_uppercase()).unwrap();
    assert!(std::sync::Arc::ptr_eq(&icon, &again));
    assert!(extract_exe_icon_bgra("C:\\definitely\\missing.exe").is_none());
}

#[cfg(windows)]
#[test]
fn startup_registry_toggle_roundtrip_restores_original_state() {
    use audiorist::system::startup::{is_startup_enabled, set_startup_enabled, startup_command};
    let original = is_startup_enabled();
    set_startup_enabled(true, true).unwrap();
    assert!(is_startup_enabled());
    set_startup_enabled(false, false).unwrap();
    assert!(!is_startup_enabled());
    set_startup_enabled(false, false).expect("removing an absent value is fine");
    if original {
        set_startup_enabled(true, false).unwrap();
    }
    let exe = Path::new(r"C:\Apps\audiorist.exe");
    assert_eq!(startup_command(exe, false), r#""C:\Apps\audiorist.exe""#);
    assert_eq!(
        startup_command(exe, true),
        r#""C:\Apps\audiorist.exe" --minimized"#
    );
}

#[cfg(windows)]
#[test]
fn system_tray_creates_and_drops_cleanly() {
    use audiorist::system::tray::{SystemTrayHandle, TrayCommand};
    // The tray window must be owned by a thread that outlives it; no events are expected here.
    let handle = std::thread::spawn(|| {
        let tray = SystemTrayHandle::new(|_cmd: TrayCommand| {});
        println!("tray create result ok = {}", tray.is_ok());
        tray.is_ok()
    });
    assert!(handle.join().unwrap(), "tray-icon must build on Windows");
}

// ----------------------------------------------- Live native plugin host (Windows)

fn stereo_block_tone(block: usize, index: usize) -> (Vec<f32>, Vec<f32>) {
    let l: Vec<f32> = (0..block)
        .map(|i| 0.25 * (TAU * 1_000.0 * (index * block + i) as f32 / SR as f32).sin())
        .collect();
    let r: Vec<f32> = l.iter().map(|s| s * 0.8).collect();
    (l, r)
}

/// Loads `desc`, drives ~1 s of 256-frame stereo blocks through it (plus a parameter poke
/// and a format change), and returns the steady-state output RMS.
fn drive_plugin(desc: &PluginDescriptor) -> Result<f32, String> {
    let mut plugin =
        load_plugin(desc.format, &desc.path, &desc.id, SR, 256).map_err(|e| e.to_string())?;
    let params = plugin.parameters();
    if let Some(p) = params.first() {
        plugin.set_parameter(p.id, p.normalized);
    }
    let mut tail = Vec::new();
    for block in 0..200 {
        let (mut l, mut r) = stereo_block_tone(256, block);
        plugin.process(&mut l, &mut r);
        if !l.iter().chain(&r).all(|s| s.is_finite() && s.abs() <= 4.0) {
            return Err(format!("non-finite/unclamped output at block {block}"));
        }
        if block >= 150 {
            tail.extend_from_slice(&l);
        }
    }
    plugin.set_format(44_100, 512).map_err(|e| e.to_string())?;
    let (mut l, mut r) = stereo_block_tone(512, 0);
    plugin.process(&mut l, &mut r);
    assert!(
        l.iter().chain(&r).all(|s| s.is_finite()),
        "post set_format output"
    );
    println!(
        "    live {:?} `{}` ({} params): steady-state rms {:.4} (input rms 0.1768)",
        desc.format,
        plugin.name(),
        params.len(),
        rms(&tail)
    );
    Ok(rms(&tail))
}

#[cfg(windows)]
static LIVE_PLUGIN_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(windows)]
#[test]
fn live_scan_and_process_real_vst3_and_vst2_plugins() {
    let _guard = LIVE_PLUGIN_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let catalog = scan_plugins(&[]);
    let count = |f: PluginFormat| catalog.iter().filter(|d| d.format == f).count();
    println!(
        "== plugin scan: {} total | VST3 {} | VST2 {} | CLAP {}",
        catalog.len(),
        count(PluginFormat::Vst3),
        count(PluginFormat::Vst2),
        count(PluginFormat::Clap)
    );
    for d in &catalog {
        println!(
            "  [{:?}] {:<28} vendor={:<18} {}",
            d.format, d.name, d.vendor, d.path
        );
    }

    // Everything installed under a known folder must be discovered.
    let expect =
        |dir: &str, needle: &str, fmt: PluginFormat| {
            if Path::new(dir).exists() {
                assert!(
                    catalog.iter().any(|d| d.format == fmt
                        && d.path.to_lowercase().contains(&needle.to_lowercase())),
                    "{needle} installed in {dir} but not discovered"
                );
            }
        };
    let vst3_dir = r"C:\Program Files\Common Files\VST3";
    expect(&format!(r"{vst3_dir}\Elgato"), "elgato", PluginFormat::Vst3);
    expect(&format!(r"{vst3_dir}\MuseFX"), "musefx", PluginFormat::Vst3);
    expect(
        &format!(r"{vst3_dir}\MONOCORE.vst3"),
        "monocore",
        PluginFormat::Vst3,
    );
    expect(
        r"C:\Program Files\VSTPlugins\ReaPlugs",
        "reaplugs",
        PluginFormat::Vst2,
    );

    let preferred = |d: &PluginDescriptor, fmt: PluginFormat, needles: &[&str]| {
        d.format == fmt && needles.iter().any(|n| d.path.to_lowercase().contains(n))
    };
    let vst3: Vec<_> = catalog
        .iter()
        .filter(|d| {
            preferred(
                d,
                PluginFormat::Vst3,
                &["elgatoeq", "elgatocompressor", "musefx"],
            )
        })
        .take(4)
        .collect();
    let vst2: Vec<_> = catalog
        .iter()
        .filter(|d| {
            preferred(
                d,
                PluginFormat::Vst2,
                &["reaeq-standalone", "reacomp-standalone"],
            )
        })
        .take(2)
        .collect();

    for (label, set) in [("VST3", &vst3), ("VST2", &vst2)] {
        if set.is_empty() {
            println!("SKIP {label}: none of the preferred plugins are installed on this machine");
            continue;
        }
        println!("== live processing {label}");
        let results: Vec<_> = set.iter().map(|d| (d, drive_plugin(d))).collect();
        for (d, r) in &results {
            if let Err(e) = r {
                println!("    {} FAILED: {e}", d.name);
            }
        }
        assert!(
            results.iter().all(|(_, r)| r.is_ok()),
            "every {label} plugin must load and process cleanly"
        );
        assert!(
            results
                .iter()
                .any(|(_, r)| r.as_ref().is_ok_and(|rms| *rms > 1e-3)),
            "at least one {label} effect must pass non-silent audio"
        );
    }
}

#[cfg(windows)]
#[test]
fn live_plugin_host_opens_and_closes_real_vst3_and_vst2_editors_without_hanging() {
    let _guard = LIVE_PLUGIN_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    use audiorist::domain::models::{ChannelConfig, ChannelKind, MixerState, PluginSlotState};
    use audiorist::plugins::PluginHostManager;

    let catalog = scan_plugins(&[]);
    let sample_vst3 = catalog
        .iter()
        .find(|d| {
            d.format == PluginFormat::Vst3
                && ["elgatoeq", "elgatocompressor", "musefx"]
                    .iter()
                    .any(|n| d.path.to_lowercase().contains(n))
        })
        .cloned();
    let sample_vst2 = catalog
        .iter()
        .find(|d| {
            d.format == PluginFormat::Vst2
                && ["reaeq-standalone", "reacomp-standalone"]
                    .iter()
                    .any(|n| d.path.to_lowercase().contains(n))
        })
        .cloned();

    let host = PluginHostManager::new(SR, 256);
    let mut state = MixerState::empty();
    let mut ch = audiorist::domain::models::ChannelState::from_config(
        ChannelConfig {
            name: "Mic".into(),
            kind: ChannelKind::Mic,
            input_device_id: None,
            color_accent: None,
            source: None,
        },
        0,
    );
    let ch_id = ch.id;
    let mut slots = Vec::new();
    for desc in sample_vst3.into_iter().chain(sample_vst2) {
        let slot = PluginSlotState::from(desc.clone());
        slots.push((desc.format, desc.name.clone(), slot.slot_id));
        ch.plugins.push(slot);
    }
    if slots.is_empty() {
        return;
    }
    state.channels.push(ch);

    host.sync_state(&state).expect("sync real VST3/VST2 slots");
    for (fmt, name, slot_id) in &slots {
        let t0 = std::time::Instant::now();
        host.open_plugin_editor(ch_id, *slot_id)
            .unwrap_or_else(|e| panic!("opening {fmt:?} `{name}` editor failed: {e}"));
        let elapsed = t0.elapsed();
        println!("    opened {fmt:?} `{name}` native editor in {elapsed:?}");
        assert!(
            elapsed < Duration::from_secs(10),
            "{fmt:?} `{name}` editor took too long ({elapsed:?})"
        );
        host.close_plugin_editor(*slot_id)
            .unwrap_or_else(|e| panic!("closing {fmt:?} `{name}` editor failed: {e}"));
    }
}
