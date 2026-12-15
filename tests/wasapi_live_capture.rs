//! Live Windows smoke test: real app discovery, endpoint enumeration, process
//! loopback, and a start -> hot-rebind -> stop cycle on the WASAPI backend.
//! Every step tolerates machines without audio hardware; nothing may panic or
//! switch the caller's COM apartment (GPUI's main thread is OLE STA).
//! Run with `cargo test -j 2 --test wasapi_live_capture -- --nocapture` for the report.
#![cfg(windows)]

use std::collections::VecDeque;
use std::time::Duration;

use audiorist::audio::{list_audio_apps, ProcessLoopbackCapture, WasapiAudioBackend};
use audiorist::domain::{
    AudioBackend, AudioDirection, AudioSource, CustomMixState, MixKind, MixerState,
};

#[test]
fn live_discovery_process_loopback_and_hot_rebind() {
    std::thread::Builder::new()
        .name("sta-caller".to_owned())
        .spawn(run)
        .expect("spawn caller thread")
        .join()
        .expect("smoke test panicked");
}

fn run() {
    let apps = list_audio_apps();
    let active = apps.iter().filter(|a| a.has_active_audio_session).count();
    println!("apps: {} ({active} with audio sessions)", apps.len());
    for app in apps.iter().take(6) {
        println!(
            "  pid {:>6}  {} ({})",
            app.pid, app.display_name, app.process_name
        );
    }
    assert!(apps.iter().all(|a| a.pid != std::process::id()));

    let backend = WasapiAudioBackend::new();
    let devices = backend.list_devices().expect("list devices");
    println!("devices: {}", devices.len());
    for d in &devices {
        println!("  {:?} default={} {}", d.direction, d.is_default, d.name);
    }

    // Process loopback lives on its own MTA thread, like the audio worker.
    std::thread::spawn(|| {
        let _ = wasapi::initialize_mta();
        match ProcessLoopbackCapture::open_exclude_self(48_000) {
            Ok(mut capture) => {
                std::thread::sleep(Duration::from_millis(300));
                let (mut l, mut r) = (VecDeque::new(), VecDeque::new());
                let frames = capture.read_stereo_into(&mut l, &mut r).expect("read");
                let peak = l.iter().chain(&r).fold(0.0f32, |m, v| m.max(v.abs()));
                println!("process loopback (exclude self): {frames} frames, peak {peak:.4}");
                assert_eq!(l.len(), r.len());
            }
            Err(e) => println!("process loopback unavailable: {e}"),
        }
    })
    .join()
    .expect("loopback thread panicked");

    let mut state = MixerState::default_studio();
    state.master.monitor.muted = true; // don't echo system audio during the test
    match backend.start(&state.engine, &state) {
        Ok(()) => {
            std::thread::sleep(Duration::from_millis(300));
            if let Some(app) = apps.first() {
                state.channels[1].set_source(AudioSource::Application {
                    process_name: app.process_name.clone(),
                    pid: Some(app.pid),
                    isolated_device_id: None,
                    isolated_device_name: None,
                });
            }
            state.channels[2].set_source(AudioSource::DefaultSystemLoopback);
            // Secondary output on a non-default render endpoint, deduped across A2 + mix.
            let spare = devices
                .iter()
                .find(|d| d.direction == AudioDirection::Output && !d.is_default);
            if let Some(dev) = spare {
                state.master.a2.output_device_id = Some(dev.id.clone());
                state.custom_mixes.push(CustomMixState {
                    id: uuid::Uuid::new_v4(),
                    name: "Smoke Mix".into(),
                    kind: MixKind::Hardware,
                    output_device_id: Some(dev.id.clone()),
                    gain_db: -96.0,
                    muted: true,
                    color_accent: "#64748B".into(),
                });
            }
            backend.apply_mixer_state(&state).expect("hot-rebind");
            std::thread::sleep(Duration::from_millis(600));
            let meters = backend.meter_snapshot();
            let status = backend.status();
            println!(
                "engine: running={} xruns={} meters_active={} channel_meters={}",
                status.running,
                status.xrun_count,
                meters.active,
                meters.channels.len()
            );
            for (ch, m) in state.channels.iter().zip(&meters.channels) {
                println!(
                    "  {:<10} {:<28} peak {:>7.1} dB",
                    ch.name,
                    format!("{:?}", ch.source)
                        .chars()
                        .take(28)
                        .collect::<String>(),
                    m.reading.peak_left_db.max(m.reading.peak_right_db)
                );
            }
            assert!(status.running, "worker must survive a hot-rebind");
            backend.stop().expect("stop");
        }
        Err(e) => println!("no render endpoint, skipped stream cycle: {e}"),
    }
    assert!(!backend.status().running);
    assert!(
        wasapi::initialize_sta().is_ok(),
        "caller COM apartment was switched to MTA"
    );
}
