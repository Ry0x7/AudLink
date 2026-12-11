//! Unified AudLink binary entrypoint: GPUI desktop studio mixer + System Tray +
//! embedded Tokio/Axum HTTP/WebSocket control API + `--headless` / `--minimized`.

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
use audlink::storage::InMemoryProfileRepository;
use audlink::system::settings::{default_settings_path, load_settings, UserSettings};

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

    init_tracing(&config.log_filter);

    let settings = match load_settings(&default_settings_path()) {
        Ok(s) => s,
        Err(err) => {
            warn!("could not load UserSettings, using defaults: {err}");
            UserSettings::default()
        }
    };
    let start_minimized = cli.minimized || settings.start_minimized;

    let audio = create_audio_backend(&config.audio_backend);
    let profiles: Arc<dyn ProfileRepository> = if config.profiles_dir.is_some() {
        config.profile_repository()?
    } else {
        Arc::new(InMemoryProfileRepository::with_default_profiles())
    };

    let engine_cfg = resolve_engine_config(
        &config,
        &settings,
        env_is_set("AUDLINK_SAMPLE_RATE"),
        env_is_set("AUDLINK_BUFFER_FRAMES"),
    );

    let mut initial_state = MixerState::default_studio();
    initial_state.engine = engine_cfg;
    initial_state.master.dual_output_mirror_audition = !settings.voicemeeter_mode;
    initial_state.master.dual_output_mode = settings.dual_output_mode;
    if let Some(dev_id) = settings
        .secondary_speakers_device_id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        initial_state.master.a2.output_device_id = Some(dev_id.to_owned());
    }

    let service = Arc::new(MixerService::new(initial_state, audio.clone(), profiles)?);
    if !settings.vst_scan_paths.is_empty() {
        service.set_plugin_scan_dirs(settings.vst_scan_paths.clone());
    }

    let startup_error = match audio.start(&engine_cfg, &service.state_snapshot()) {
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
