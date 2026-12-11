//! Unified AudLink binary entrypoint: GPUI desktop studio mixer + System Tray +
//! embedded Tokio/Axum HTTP/WebSocket control API + `--headless` / `--minimized`.
// GUI subsystem: no console window on launch. `--headless` reattaches to the parent console.
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::process::ExitCode;
use std::sync::Arc;
use std::thread;

use tokio::sync::oneshot;
use tracing::{error, info, warn};
use tracing_subscriber::EnvFilter;

use audlink::api::serve_http;
use audlink::audio::create_audio_backend;
use audlink::config::AppConfig;
use audlink::domain::models::{AudioEngineConfig, MixerState};
use audlink::domain::ports::ProfileRepository;
use audlink::domain::service::MixerService;
use audlink::domain::validation::validate_engine_config;
use audlink::storage::{
    create_profile_repository, seed_default_profiles, InMemoryProfileRepository,
};
use audlink::system::settings::{default_settings_path, load_settings, UserSettings};
use audlink::system::single_instance::{SingleInstanceGuard, SingleInstanceStatus};
use audlink::system::state_store::{
    default_profiles_dir, default_state_path, flush_mixer_state, load_mixer_state,
    mark_plugin_restore_done, plugin_sentinel_path, prepare_plugin_startup,
    restore_deferred_plugins, restore_service, spawn_autosave,
};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct CliFlags {
    headless: bool,
    minimized: bool,
}

fn parse_cli_flags<I, S>(args: I) -> CliFlags
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut flags = CliFlags::default();
    for arg in args {
        match arg.as_ref() {
            "--headless" => flags.headless = true,
            "--minimized" => flags.minimized = true,
            _ => {}
        }
    }
    flags
}

fn env_is_set(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| !v.trim().is_empty())
}

/// Applies persisted `UserSettings` engine options unless explicitly overridden by env vars.
fn resolve_engine_config(
    config: &AppConfig,
    settings: &UserSettings,
    sr_overridden: bool,
    buf_overridden: bool,
) -> AudioEngineConfig {
    let base = config.audio_engine_config();
    let candidate = AudioEngineConfig {
        sample_rate: if sr_overridden {
            base.sample_rate
        } else {
            settings.sample_rate
        },
        buffer_frames: if buf_overridden {
            base.buffer_frames
        } else {
            settings.buffer_frames
        },
        exclusive_mode: settings.exclusive_mode,
    };
    if validate_engine_config(&candidate).is_ok() {
        candidate
    } else {
        base
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("audlink fatal error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> audlink::Result<()> {
    let mut config = AppConfig::from_env()?;
    let cli = parse_cli_flags(std::env::args().skip(1));
    if cli.headless {
        config.headless = true;
    }
    #[cfg(windows)]
    if config.headless {
        // SAFETY: argument-only Win32 call; failing (no parent console) is harmless.
        let _ = unsafe {
            windows::Win32::System::Console::AttachConsole(
                windows::Win32::System::Console::ATTACH_PARENT_PROCESS,
            )
        };
    }

    init_tracing(&config.log_filter);
    audlink::system::realtime::configure_process_realtime();

    // On normal Windows GUI launches (no custom QA bind address), enforce single-instance
    // so double-clicking audlink.exe wakes a tray-hidden instance instead of spawning a duplicate.
    let (_single_instance_guard, activate_rx) =
        if !config.headless && !env_is_set("AUDLINK_BIND_ADDR") {
            match SingleInstanceGuard::acquire() {
                Ok(SingleInstanceStatus::Primary { guard, activate_rx }) => {
                    (Some(guard), Some(activate_rx))
                }
                Ok(SingleInstanceStatus::SecondarySignaled) => {
                    info!("signaled already-running AudLink instance to activate; exiting");
                    return Ok(());
                }
                Err(err) => {
                    warn!("single-instance guard unavailable, continuing launch: {err}");
                    (None, None)
                }
            }
        } else {
            (None, None)
        };

    let settings = match load_settings(&default_settings_path()) {
        Ok(s) => s,
        Err(err) => {
            warn!("could not load UserSettings, using defaults: {err}");
            UserSettings::default()
        }
    };
    // Manual double-clicks always show the main window; only `--minimized` (login Run key) hides to tray.
    let start_minimized = cli.minimized;

    let audio = create_audio_backend(&config.audio_backend);
    let profiles_dir = config
        .profiles_dir
        .clone()
        .unwrap_or_else(default_profiles_dir);
    let profiles: Arc<dyn ProfileRepository> = match create_profile_repository(Some(&profiles_dir))
    {
        Ok(repo) => {
            if let Err(err) = seed_default_profiles(repo.as_ref()) {
                warn!("could not seed default profiles: {err}");
            }
            repo
        }
        Err(err) => {
            warn!("profiles will not persist this session: {err}");
            Arc::new(InMemoryProfileRepository::with_default_profiles())
        }
    };

    let engine_cfg = resolve_engine_config(
        &config,
        &settings,
        env_is_set("AUDLINK_SAMPLE_RATE"),
        env_is_set("AUDLINK_BUFFER_FRAMES"),
    );

    // Engine options and the Voicemeeter mirror flag are owned by `settings.json`.
    let sync_settings = |mut state: MixerState| {
        state.engine = engine_cfg;
        state.master.dual_output_mirror_audition = !settings.voicemeeter_mode;
        state
    };
    let fresh_state = || {
        let mut state = MixerState::default_studio();
        state.master.dual_output_mode = settings.dual_output_mode;
        if let Some(dev_id) = settings
            .secondary_speakers_device_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            state.master.a2.output_device_id = Some(dev_id.to_owned());
        }
        sync_settings(state)
    };

    let state_path = default_state_path();
    let sentinel_path = plugin_sentinel_path(&state_path);
    let saved = load_mixer_state(&state_path).unwrap_or_else(|err| {
        warn!("could not load saved mixer state, using defaults: {err}");
        None
    });
    let mut safe_mode_warning: Option<String> = None;
    let mut deferred_plugins = Vec::new();
    let service = match saved {
        Some(saved) => {
            let mut restored_mixer = sync_settings(saved.mixer);
            let plan = prepare_plugin_startup(&mut restored_mixer, &state_path);
            safe_mode_warning = plan.safe_mode_warning;
            deferred_plugins = plan.deferred_plugins;
            let service = restore_service(restored_mixer, audio.clone(), profiles.clone())
                .or_else(|err| {
                    warn!("discarding saved mixer state: {err}");
                    deferred_plugins.clear();
                    MixerService::new(fresh_state(), audio.clone(), profiles.clone())
                })?;
            if let Err(err) = service.set_sound_pads(saved.sound_pads) {
                warn!("could not restore soundboard pads: {err}");
            }
            info!(path = %state_path.display(), "restored saved mixer state");
            service
        }
        None => {
            mark_plugin_restore_done(&sentinel_path);
            MixerService::new(fresh_state(), audio.clone(), profiles)?
        }
    };
    let service = Arc::new(service);
    if !settings.vst_scan_paths.is_empty() {
        service.set_plugin_scan_dirs(settings.vst_scan_paths.clone());
    }
    if let Err(err) = spawn_autosave(service.clone(), state_path.clone()) {
        warn!("mixer state autosave unavailable: {err}");
    }

    let audio_error = match audio.start(&engine_cfg, &service.state_snapshot()) {
        Ok(()) => {
            info!(
                backend = audio.backend_name(),
                sample_rate = engine_cfg.sample_rate,
                buffer_frames = engine_cfg.buffer_frames,
                exclusive_mode = engine_cfg.exclusive_mode,
                "audio engine started"
            );
            None
        }
        Err(err) => {
            warn!("audio engine failed to start cleanly: {err}");
            Some(err.to_string())
        }
    };
    let startup_error = match (safe_mode_warning, audio_error) {
        (Some(safe_msg), Some(audio_msg)) => Some(format!("{safe_msg} ({audio_msg})")),
        (safe_msg, audio_msg) => safe_msg.or(audio_msg),
    };

    // Load persisted enabled VST/CLAP plugins off the main thread after engine format is active,
    // guarded per-slot by the crash sentinel so the GPUI window always opens immediately.
    if !deferred_plugins.is_empty() {
        let restore_service = service.clone();
        let restore_sentinel = sentinel_path.clone();
        if let Err(err) = thread::Builder::new()
            .name("audlink-plugin-restore".to_owned())
            .spawn(move || {
                let _ = restore_deferred_plugins(
                    &restore_service,
                    &deferred_plugins,
                    &restore_sentinel,
                );
            })
        {
            warn!("could not spawn deferred plugin restore thread: {err}");
        }
    }

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let bind_addr = config.bind_addr;
    let api_service = service.clone();

    let api_thread = thread::Builder::new()
        .name("audlink-api".to_owned())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(err) => {
                    error!("failed to build Tokio runtime for HTTP API: {err}");
                    return;
                }
            };

            rt.block_on(async move {
                let shutdown = async move {
                    let _ = shutdown_rx.await;
                };
                if let Err(err) = serve_http(bind_addr, api_service, shutdown).await {
                    error!("embedded HTTP API exited with error: {err}");
                }
            });
        })
        .map_err(|err| {
            audlink::AudLinkError::Internal(format!("failed to spawn API thread: {err}"))
        })?;

    let outcome = if config.headless {
        info!(
            bind_addr = %config.bind_addr,
            backend = audio.backend_name(),
            "audlink running in headless mode (press Ctrl+C to stop)"
        );
        wait_for_ctrl_c();
        flush_mixer_state(&service, &state_path);
        let _ = shutdown_tx.send(());
        Ok(())
    } else {
        audlink::ui::run_app(
            service,
            audio.clone(),
            config,
            settings,
            start_minimized,
            startup_error,
            Some(shutdown_tx),
            activate_rx,
        )
    };

    if let Err(err) = audio.stop() {
        warn!("audio engine stop returned error: {err}");
    }
    if api_thread.join().is_err() {
        warn!("audlink-api thread panicked during shutdown");
    }

    outcome
}

fn init_tracing(filter: &str) {
    let env_filter = EnvFilter::try_new(filter).unwrap_or_else(|_| EnvFilter::new("audlink=info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(env_filter)
        .with_target(false)
        .try_init();
}

fn wait_for_ctrl_c() {
    if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        let _ = rt.block_on(tokio::signal::ctrl_c());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_flag_parser_handles_headless_and_minimized() {
        assert_eq!(
            parse_cli_flags(["--headless"]),
            CliFlags {
                headless: true,
                minimized: false
            }
        );
        assert_eq!(
            parse_cli_flags(["--minimized"]),
            CliFlags {
                headless: false,
                minimized: true
            }
        );
        assert_eq!(
            parse_cli_flags(["--minimized", "--headless", "--unknown"]),
            CliFlags {
                headless: true,
                minimized: true
            }
        );
    }

    #[test]
    fn engine_config_merges_settings_and_honors_env_overrides() {
        let cfg = AppConfig {
            sample_rate: 96_000,
            buffer_frames: 512,
            ..AppConfig::default()
        };
        let settings = UserSettings {
            sample_rate: 44_100,
            buffer_frames: 128,
            exclusive_mode: true,
            ..UserSettings::default()
        };

        // Without env overrides, persisted settings win.
        let resolved = resolve_engine_config(&cfg, &settings, false, false);
        assert_eq!(resolved.sample_rate, 44_100);
        assert_eq!(resolved.buffer_frames, 128);
        assert!(resolved.exclusive_mode);

        // Explicit env overrides win over saved settings.
        let env_wins = resolve_engine_config(&cfg, &settings, true, true);
        assert_eq!(env_wins.sample_rate, 96_000);
        assert_eq!(env_wins.buffer_frames, 512);
        assert!(env_wins.exclusive_mode);

        // Corrupt settings values fall back safely to AppConfig defaults.
        let invalid = UserSettings {
            sample_rate: 123,
            buffer_frames: 1,
            ..settings
        };
        let fallback = resolve_engine_config(&cfg, &invalid, false, false);
        assert_eq!(fallback.sample_rate, 96_000);
        assert_eq!(fallback.buffer_frames, 512);
    }
}
