//! Adversarial boundary, determinism, REA Wave Link parity, and concurrency
//! invariant tests. Zero sleeps, fully deterministic.

use std::sync::{Arc, Barrier};
use std::thread;

use audtato::audio::elgato::{is_elgato_virtual, suggested_channel_kind};
use audtato::audio::{AudioMixerEngine, MockAudioBackend};
use audtato::domain::models::{
    db_to_linear, AudioEngineConfig, AudioEnhancerConfig, AudioEnhancerPreset, ChannelKind,
    DspChainConfig, MixerState, OutputBus, Profile,
};
use audtato::domain::ports::{AudioBackend, ProfileRepository};
use audtato::domain::service::MixerService;
use audtato::domain::validation::validate_mixer_snapshot;
use audtato::dsp::ChannelDspProcessor;
use audtato::storage::{InMemoryProfileRepository, JsonFileProfileRepository};
use audtato::AudTatoError;

fn extreme_dsp_config() -> DspChainConfig {
    let mut cfg = DspChainConfig {
        dsp_bypass: false,
        ..Default::default()
    };
    cfg.eq.enabled = true;
    cfg.eq.high_pass.enabled = true;
    cfg.eq.high_pass.freq_hz = 80.0;
    cfg.eq.high_pass.q = 0.707;
    for band in &mut cfg.eq.bands {
        band.enabled = true;
        band.gain_db = 18.0;
    }
    cfg.noise_gate.enabled = true;
    cfg.noise_gate.threshold_db = -45.0;
    cfg.noise_gate.attack_ms = 1.0;
    cfg.noise_gate.hold_ms = 10.0;
    cfg.noise_gate.release_ms = 40.0;
    cfg.noise_gate.hysteresis_db = 6.0;
    cfg.noise_gate.range_db = -60.0;
    cfg.noise_gate.sidechain_hpf = true;
    cfg.compressor.enabled = true;
    cfg.compressor.threshold_db = -24.0;
    cfg.compressor.ratio = 8.0;
    cfg.compressor.attack_ms = 1.0;
    cfg.compressor.release_ms = 50.0;
    cfg.compressor.makeup_gain_db = 12.0;
    cfg.compressor.knee_db = 12.0;
    cfg.auto_gain.enabled = true;
    cfg.auto_gain.target_lufs = -16.0;
    cfg.auto_gain.max_boost_db = 30.0;
    cfg.auto_gain.max_cut_db = 24.0;
    cfg.auto_gain.speed = 1.0;
    cfg.voice_enhancer.enabled = true;
    cfg.voice_enhancer.plosive_reduction = 1.0;
    cfg.voice_enhancer.breath_control = 1.0;
    cfg.voice_enhancer.warmth = 1.0;
    cfg.voice_enhancer.presence = 1.0;
    cfg.audio_enhancer = AudioEnhancerConfig {
        enabled: true,
        preset: AudioEnhancerPreset::Custom,
        bass_boost: 1.0,
        clarity: 1.0,
        stereo_width: 2.0,
        loudness_mode: 1.0,
        footsteps_boost: 1.0,
    };
    cfg.limiter.enabled = true;
    cfg.limiter.ceiling_db = -1.0;
    cfg.limiter.release_ms = 30.0;
    cfg
}

fn sine_block(
    frames: usize,
    freq_hz: f32,
    sample_rate: u32,
    amp: f32,
    phase_offset: usize,
) -> Vec<f32> {
    let sr = sample_rate as f32;
    (0..frames)
        .map(|i| {
            let t = (phase_offset + i) as f32 / sr;
            (2.0 * std::f32::consts::PI * freq_hz * t).sin() * amp
        })
        .collect()
}

#[test]
fn dsp_extreme_abuse_stays_finite_bounded_deterministic_and_recovers() {
    let cfg = extreme_dsp_config();
    let ceiling = db_to_linear(-1.0);
    let tolerance = 1e-4;

    let mut proc_a = ChannelDspProcessor::with_config(48_000, &cfg);
    let mut proc_b = ChannelDspProcessor::with_config(48_000, &cfg);

    let abuse_l = [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        1e-35_f32,
        -1e-35_f32,
        1e6_f32,
        -1e6_f32,
        f32::NAN,
        1e6_f32,
        0.0,
    ];
    let abuse_r = [
        f32::NEG_INFINITY,
        f32::NAN,
        f32::INFINITY,
        -1e-35_f32,
        1e-35_f32,
        -1e6_f32,
        1e6_f32,
        f32::INFINITY,
        -1e6_f32,
        0.0,
    ];

    // Hammer both processors across multiple blocks of pathological samples.
    for _ in 0..8 {
        let mut la = abuse_l.to_vec();
        let mut ra = abuse_r.to_vec();
        let mut lb = abuse_l.to_vec();
        let mut rb = abuse_r.to_vec();

        proc_a.process_block(&mut la, &mut ra);
        proc_b.process_block(&mut lb, &mut rb);

        assert_eq!(la, lb, "DSP left channel must be deterministic under abuse");
        assert_eq!(
            ra, rb,
            "DSP right channel must be deterministic under abuse"
        );

        for &s in la.iter().chain(ra.iter()) {
            assert!(s.is_finite(), "non-finite output sample under abuse: {s}");
            assert!(
                s.abs() <= ceiling + tolerance,
                "sample {s} exceeded -1.0 dB ceiling ({ceiling})"
            );
        }
    }

    // Subsequent clean sine waves must recover with zero persistent NaN poisoning.
    let mut recovered_energy = 0.0_f32;
    for block_idx in 0..16 {
        let mut la = sine_block(256, 1000.0, 48_000, 0.25, block_idx * 256);
        let mut ra = la.clone();
        let mut lb = la.clone();
        let mut rb = ra.clone();

        proc_a.process_block(&mut la, &mut ra);
        proc_b.process_block(&mut lb, &mut rb);

        assert_eq!(la, lb, "recovered left channel must remain deterministic");
        assert_eq!(ra, rb, "recovered right channel must remain deterministic");

        for &s in la.iter().chain(ra.iter()) {
            assert!(s.is_finite(), "persistent NaN/Inf after recovery: {s}");
            assert!(
                s.abs() <= ceiling + tolerance,
                "recovered sample {s} exceeded ceiling ({ceiling})"
            );
        }
        if block_idx >= 8 {
            recovered_energy += la.iter().map(|x| x.abs()).sum::<f32>();
        }
    }

    assert!(
        recovered_energy > 1.0,
        "expected clean sine recovery after abuse, got energy {recovered_energy}"
    );
}

#[test]
fn edge_block_sizes_and_rapid_sample_rate_transitions() {
    let cfg = extreme_dsp_config();
    let ceiling = db_to_linear(-1.0);
    let block_sizes = [0_usize, 1, 7, 257, 1024];
    let sample_rates = [44_100_u32, 48_000, 96_000, 192_000];

    let mut dsp = ChannelDspProcessor::with_config(44_100, &cfg);
    for &sr in &sample_rates {
        dsp.set_sample_rate(sr);
        assert_eq!(dsp.sample_rate(), sr);
        for &n in &block_sizes {
            let mut l = sine_block(n, 440.0, sr, 0.5, 0);
            let mut r = sine_block(n, 880.0, sr, 0.5, 0);
            dsp.process_block(&mut l, &mut r);
            assert!(
                l.iter()
                    .chain(r.iter())
                    .all(|&s| s.is_finite() && s.abs() <= ceiling + 1e-4),
                "DSP failed at sr={sr}, block_size={n}"
            );
        }
    }

    let mut state = MixerState::default_studio();
    for ch in &mut state.channels {
        ch.dsp_chain = cfg;
    }
    let mut engine = AudioMixerEngine::new(44_100, 1024);
    engine.set_state(&state);

    for &sr in &sample_rates {
        engine.reconfigure(&AudioEngineConfig {
            sample_rate: sr,
            buffer_frames: 1024,
            exclusive_mode: false,
            safe_buffer_mode: false,
        });
        assert_eq!(engine.sample_rate(), sr);

        for &n in &block_sizes {
            let in_l = sine_block(n, 440.0, sr, 0.4, 0);
            let in_r = sine_block(n, 660.0, sr, 0.4, 0);
            let mut ml = vec![0.0_f32; n];
            let mut mr = vec![0.0_f32; n];
            let mut sl = vec![0.0_f32; n];
            let mut sr_buf = vec![0.0_f32; n];

            let snap =
                engine.process_block(&[(&in_l, &in_r)], &mut ml, &mut mr, &mut sl, &mut sr_buf);
            assert_eq!(snap.channels.len(), state.channels.len());
            for &s in ml.iter().chain(&mr).chain(&sl).chain(&sr_buf) {
                assert!(
                    s.is_finite() && s.abs() <= ceiling + 1e-4,
                    "engine sample invalid at sr={sr}, block_size={n}: {s}"
                );
            }
        }
    }
}

#[test]
fn rea_wavelink_endpoint_classification_parity() {
    let elgato_cases = [
        ("Wave Link System", ChannelKind::System),
        ("Wave Link Game", ChannelKind::Game),
        ("Wave Link Music", ChannelKind::Music),
        ("Wave Link Browser", ChannelKind::Browser),
        ("Wave Link Voice Chat", ChannelKind::VoiceChat),
        ("Wave Link SFX", ChannelKind::Sfx),
        ("Wave Link Aux 1", ChannelKind::Aux),
        ("Wave Link Aux 2", ChannelKind::Aux),
        ("Wave Link MicrophoneFX", ChannelKind::Mic),
        ("Wave Link Monitor", ChannelKind::Custom),
        ("Wave Link Stream", ChannelKind::Custom),
        ("System (Elgato Virtual Audio)", ChannelKind::System),
        ("Wave Mic 1", ChannelKind::Mic),
        ("XLR Mic 1", ChannelKind::Mic),
    ];

    for (name, expected_kind) in elgato_cases {
        assert!(
            is_elgato_virtual(name),
            "expected Elgato virtual/hardware match for `{name}`"
        );
        assert_eq!(
            suggested_channel_kind(name),
            Some(expected_kind),
            "unexpected channel kind for `{name}`"
        );
    }

    for non_elgato in [
        "Realtek(R) Audio",
        "Speakers (Realtek High Definition Audio)",
        "Headphones (USB Audio Device)",
        "NVIDIA High Definition Audio",
    ] {
        assert!(
            !is_elgato_virtual(non_elgato),
            "non-Elgato device `{non_elgato}` must not match"
        );
        assert_eq!(suggested_channel_kind(non_elgato), None);
    }
}

#[test]
fn concurrent_service_mutations_preserve_valid_state_without_deadlock() {
    let state = MixerState::default_studio();
    let channel_ids: Vec<_> = state.channels.iter().map(|c| c.id).collect();
    let backend = Arc::new(MockAudioBackend::new());
    backend
        .start(&state.engine, &state)
        .expect("start mock backend");
    let profiles = Arc::new(InMemoryProfileRepository::new());
    let service = Arc::new(MixerService::new(state, backend, profiles).expect("service init"));

    // Seed baseline profiles so concurrent activate_profile calls always have valid targets.
    service.save_profile("Baseline").expect("seed Baseline");
    service.save_profile("Stream").expect("seed Stream");

    let barrier = Arc::new(Barrier::new(4));
    let mut handles = Vec::new();

    for worker in 0..4_usize {
        let svc = service.clone();
        let ids = channel_ids.clone();
        let b = barrier.clone();
        handles.push(thread::spawn(move || {
            b.wait();
            for step in 0..40_usize {
                let ch_id = ids[(worker + step) % ids.len()];
                let bus = if (worker + step) % 2 == 0 {
                    OutputBus::Monitor
                } else {
                    OutputBus::Stream
                };
                match (worker + step) % 6 {
                    0 => {
                        let gain = -24.0 + ((step % 12) as f32) * 2.0;
                        let _ = svc.set_channel_gain(ch_id, bus, gain);
                    }
                    1 => {
                        let _ = svc.toggle_channel_mute(ch_id, bus);
                    }
                    2 => {
                        let _ = svc.toggle_channel_solo(ch_id);
                    }
                    3 => {
                        let _ = svc.set_monitor_output_mix(bus);
                    }
                    4 => {
                        let name = format!("Worker {worker}");
                        svc.save_profile(&name).expect("save_profile must succeed");
                    }
                    _ => {
                        let target = if step % 2 == 0 { "Baseline" } else { "Stream" };
                        let _ = svc.activate_profile(target);
                    }
                }
            }
        }));
    }

    for handle in handles {
        handle.join().expect("worker thread must not panic");
    }

    let final_state = service.state_snapshot();
    validate_mixer_snapshot(&final_state.to_snapshot())
        .expect("final MixerState must satisfy all invariants");
    assert_eq!(final_state.channels.len(), channel_ids.len());
    assert!(final_state.revision > 0);
}

#[test]
fn json_file_profile_repository_adversarial_resilience() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = JsonFileProfileRepository::new(dir.path()).expect("repo init");
    let base_snapshot = MixerState::default_studio().to_snapshot();

    // 1. Path traversal and invalid name rejection across every operation.
    let overlong = "a".repeat(49);
    let bad_names = ["../pwn", "a/b", r"a\b", "", "   ", overlong.as_str()];
    for bad in bad_names {
        let profile = Profile {
            name: bad.to_owned(),
            updated_at_ms: 1,
            snapshot: base_snapshot.clone(),
        };
        assert!(
            matches!(
                repo.save_profile(profile),
                Err(AudTatoError::Validation { .. })
            ),
            "save_profile must reject `{bad}`"
        );
        assert!(
            matches!(repo.get_profile(bad), Err(AudTatoError::Validation { .. })),
            "get_profile must reject `{bad}`"
        );
        assert!(
            matches!(
                repo.delete_profile(bad),
                Err(AudTatoError::Validation { .. })
            ),
            "delete_profile must reject `{bad}`"
        );
    }
    assert!(
        repo.list_profiles().expect("clean list").is_empty(),
        "no files should be created for rejected profile names"
    );

    // 2. Atomic overwrite preserves valid data and leaves no stray temp files.
    let v1 = Profile {
        name: "Live Set".to_owned(),
        updated_at_ms: 100,
        snapshot: base_snapshot.clone(),
    };
    repo.save_profile(v1).expect("save v1");

    let mut modified_state = MixerState::default_studio();
    modified_state.master.monitor.gain_db = -6.0;
    modified_state.master.monitor.sync_linear_gain();
    let v2 = Profile {
        name: "Live Set".to_owned(),
        updated_at_ms: 200,
        snapshot: modified_state.to_snapshot(),
    };
    repo.save_profile(v2.clone()).expect("atomic overwrite v2");

    let reloaded = repo
        .get_profile("Live Set")
        .expect("reload v2")
        .expect("Live Set present");
    assert_eq!(reloaded, v2);

    let entries: Vec<String> = std::fs::read_dir(dir.path())
        .expect("read dir")
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries, vec!["Live Set.json".to_owned()]);

    // 3. Corrupt JSON file surfaces AudTatoError::Storage without panicking, and
    // overwriting with valid JSON recovers cleanly.
    let corrupt_path = dir.path().join("Corrupt.json");
    std::fs::write(&corrupt_path, "{ not valid json").expect("write corrupt file");

    assert!(
        matches!(repo.get_profile("Corrupt"), Err(AudTatoError::Storage(_))),
        "corrupt get_profile must return AudTatoError::Storage"
    );
    assert!(
        matches!(repo.list_profiles(), Err(AudTatoError::Storage(_))),
        "corrupt list_profiles must return AudTatoError::Storage"
    );

    let repaired = Profile {
        name: "Corrupt".to_owned(),
        updated_at_ms: 300,
        snapshot: base_snapshot,
    };
    repo.save_profile(repaired.clone())
        .expect("atomic overwrite heals corrupt profile");
    assert_eq!(
        repo.get_profile("Corrupt").expect("repaired get"),
        Some(repaired)
    );
    assert_eq!(repo.list_profiles().expect("repaired list").len(), 2);
}
