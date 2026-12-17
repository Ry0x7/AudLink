//! Unified AudTato binary entrypoint: GPUI desktop studio mixer + System Tray +
//! embedded Tokio/Axum HTTP/WebSocket control API + `--headless` / `--minimized`.
// GUI subsystem: no console window on launch. `--headless` reattaches to the parent console.
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::thread;

use tokio::sync::oneshot;
use tracing::{error, info, warn};
use tracing_subscriber::EnvFilter;

use audtato::api::{serve_http_with_backup_store, ApiBackupStore};
use audtato::audio::create_audio_backend;
use audtato::config::AppConfig;
use audtato::domain::models::{AudioEngineConfig, AudioSource, MixerSnapshot, MixerState};
use audtato::domain::ports::ProfileRepository;
use audtato::domain::service::MixerService;
use audtato::domain::validation::{validate_engine_config, validate_mixer_snapshot};
use audtato::storage::{
    create_profile_repository, seed_default_profiles, InMemoryProfileRepository,
};
use audtato::system::backup::{format_import_summary, maybe_auto_migrate_legacy_data, BackupPaths};
use audtato::system::settings::{default_settings_path, load_settings, MixerLayout, UserSettings};
use audtato::system::single_instance::{SingleInstanceGuard, SingleInstanceStatus};
use audtato::system::state_store::{
    default_profiles_dir, default_state_path, flush_mixer_state, load_mixer_state,
    load_workspace_snapshot, mark_plugin_restore_done, plugin_sentinel_path,
    prepare_plugin_startup, restore_deferred_plugins, restore_service, save_workspace_snapshot,
    spawn_autosave, MixerWorkspace,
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
        safe_buffer_mode: settings.safe_buffer_mode,
    };
    if validate_engine_config(&candidate).is_ok() {
        candidate
    } else {
        base
    }
}

/// Applies `settings.json` engine & dual-output options without clobbering Voicemeeter independent buses.
fn apply_startup_settings(
    mut state: MixerState,
    engine_cfg: AudioEngineConfig,
    settings: &UserSettings,
) -> MixerState {
    state.engine = engine_cfg;
    if state.master.voicemeeter_mode {
        state.master.dual_output_mirror_audition = false;
    } else {
        state.master.dual_output_mirror_audition = true;
        state.master.dual_output_mode = settings.dual_output_mode;
        state.master.a2.output_device_id = settings
            .secondary_speakers_device_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
    }
    state
}

fn snapshot_to_startup_state(
    mut snapshot: MixerSnapshot,
    engine: AudioEngineConfig,
    voicemeeter_mode: bool,
) -> MixerState {
    for ch in &mut snapshot.channels {
        if let AudioSource::Application { pid, .. } = &mut ch.source {
            *pid = None;
        }
    }
    snapshot.master.voicemeeter_mode = voicemeeter_mode;
    snapshot.master.dual_output_mirror_audition = !voicemeeter_mode;
    MixerState {
        channels: snapshot.channels,
        master: snapshot.master,
        engine,
        active_profile: None,
        revision: 0,
        custom_mixes: snapshot.custom_mixes,
        mix_order: snapshot.mix_order,
        selected_spectrum_channel: None,
    }
}

fn load_backup_profile_snapshot(
    profiles: &dyn ProfileRepository,
    candidates: &[&str],
) -> Option<MixerSnapshot> {
    let summaries = profiles.list_profiles().ok();
    for target in candidates {
        let profile = match profiles.get_profile(target) {
            Ok(Some(p)) => Some(p),
            Ok(None) => summaries
                .as_ref()
                .and_then(|list| list.iter().find(|s| s.name.eq_ignore_ascii_case(target)))
                .and_then(|s| profiles.get_profile(&s.name).ok().flatten()),
            Err(err) => {
                warn!("could not read backup profile `{target}`: {err}");
                continue;
            }
        };
        if let Some(p) = profile {
            match validate_mixer_snapshot(&p.snapshot) {
                Ok(()) => return Some(p.snapshot),
                Err(err) => warn!("ignoring invalid backup profile `{}`: {err}", p.name),
            }
        }
    }
    None
}

/// Synchronizes in-memory `UserSettings` mode/layout/pro flags with the resolved startup `MixerState`
/// so Wave Link Matrix never boots with Potato flags (or vice versa).
fn sync_startup_settings_to_state(settings: &mut UserSettings, state: &MixerState) {
    let vm = state.master.voicemeeter_mode;
    settings.voicemeeter_mode = vm;
    if vm {
        settings.set_mixer_layout(MixerLayout::Vertical);
    } else if settings.effective_mixer_layout() != MixerLayout::Matrix {
        settings.set_mixer_layout(MixerLayout::Matrix);
    }
    settings.pro_mode = settings.effective_pro_mode(vm);
}

/// Aligns saved `state.json` with `settings.json` layout/mode so a cross-mode `state.json`
/// never bleeds into Wave Link Matrix or Voicemeeter Console on startup.
fn align_startup_workspace(
    saved: MixerState,
    settings: &UserSettings,
    state_path: &Path,
    profiles: &dyn ProfileRepository,
) -> MixerState {
    let layout = settings.effective_mixer_layout();
    if layout == MixerLayout::Matrix && saved.master.voicemeeter_mode {
        if let Err(err) = save_workspace_snapshot(
            state_path,
            MixerWorkspace::Voicemeeter,
            &saved.to_snapshot(),
        ) {
            warn!("could not back up Voicemeeter state before startup auto-heal: {err}");
        }
        let restored_snap = match load_workspace_snapshot(state_path, MixerWorkspace::WaveLink) {
            Ok(Some(snap)) => Some(snap),
            Ok(None) => None,
            Err(err) => {
                warn!("ignoring unreadable Wave Link workspace snapshot: {err}");
                None
            }
        }
        .or_else(|| {
            load_backup_profile_snapshot(
                profiles,
                &["Before Voicemeeter Potato", "Before Voicemeeter Import"],
            )
        })
        .unwrap_or_else(|| MixerState::default_studio().to_snapshot());
        info!("healed Voicemeeter state leaked into Wave Link Matrix layout");
        return snapshot_to_startup_state(restored_snap, saved.engine, false);
    }

    if layout != MixerLayout::Matrix && settings.voicemeeter_mode && !saved.master.voicemeeter_mode
    {
        match load_workspace_snapshot(state_path, MixerWorkspace::Voicemeeter) {
            Ok(Some(vm_snap)) => {
                if let Err(err) = save_workspace_snapshot(
                    state_path,
                    MixerWorkspace::WaveLink,
                    &saved.to_snapshot(),
                ) {
                    warn!("could not back up Wave Link state before Voicemeeter restore: {err}");
                }
                info!("aligned startup mixer state to saved Voicemeeter workspace");
                return snapshot_to_startup_state(vm_snap, saved.engine, true);
            }
            Ok(None) => {}
            Err(err) => warn!("ignoring unreadable Voicemeeter workspace snapshot: {err}"),
        }
    }

    saved
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("audtato fatal error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> audtato::Result<()> {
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
    audtato::system::realtime::configure_process_realtime();

    // On normal Windows GUI launches (no custom QA bind address), enforce single-instance
    // so double-clicking audtato.exe wakes a tray-hidden instance instead of spawning a duplicate.
    let (_single_instance_guard, activate_rx) =
        if !config.headless && !env_is_set("AUDTATO_BIND_ADDR") {
            match SingleInstanceGuard::acquire() {
                Ok(SingleInstanceStatus::Primary { guard, activate_rx }) => {
                    (Some(guard), Some(activate_rx))
                }
                Ok(SingleInstanceStatus::SecondarySignaled) => {
                    info!("signaled already-running AudTato instance to activate; exiting");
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

    let mut startup_notice: Option<String> = None;
    if !env_is_set("AUDTATO_STATE_PATH") && !env_is_set("AUDTATO_PROFILES_DIR") {
        match maybe_auto_migrate_legacy_data(&BackupPaths::default_app_paths()) {
            Ok(Some(report)) => {
                let summary = format_import_summary(&report.summary);
                info!(
                    source_app = %report.source_app,
                    source_dir = %report.source_dir.display(),
                    "{summary}"
                );
                startup_notice = Some(summary);
            }
            Ok(None) => {}
            Err(err) => warn!("could not auto-migrate legacy AudLink/Audiorist data: {err}"),
        }
    }

    let mut settings = match load_settings(&default_settings_path()) {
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
        env_is_set("AUDTATO_SAMPLE_RATE"),
        env_is_set("AUDTATO_BUFFER_FRAMES"),
    );

    // Engine options and Dual Physical Output settings are owned by `settings.json`
    // unless saved state is in Voicemeeter independent-bus mode.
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
            let aligned =
                align_startup_workspace(saved.mixer, &settings, &state_path, profiles.as_ref());
            let mut restored_mixer = apply_startup_settings(aligned, engine_cfg, &settings);
            let plan = prepare_plugin_startup(&mut restored_mixer, &state_path);
            safe_mode_warning = plan.safe_mode_warning;
            deferred_plugins = plan.deferred_plugins;
            let service = restore_service(restored_mixer, audio.clone(), profiles.clone())
                .or_else(|err| {
                    warn!("discarding saved mixer state: {err}");
                    deferred_plugins.clear();
                    MixerService::new(
                        apply_startup_settings(MixerState::default_studio(), engine_cfg, &settings),
                        audio.clone(),
                        profiles.clone(),
                    )
                })?;
            if let Err(err) = service.set_sound_pads(saved.sound_pads) {
                warn!("could not restore soundboard pads: {err}");
            }
            info!(path = %state_path.display(), "restored saved mixer state");
            service
        }
        None => {
            mark_plugin_restore_done(&sentinel_path);
            let want_vm = settings.voicemeeter_mode
                && settings.effective_mixer_layout() != MixerLayout::Matrix;
            let initial = if want_vm {
                match load_workspace_snapshot(&state_path, MixerWorkspace::Voicemeeter) {
                    Ok(Some(vm_snap)) => snapshot_to_startup_state(vm_snap, engine_cfg, true),
                    _ => {
                        let devs = audio.list_devices().unwrap_or_default();
                        MixerState::voicemeeter_potato_preset(&devs)
                    }
                }
            } else {
                match load_workspace_snapshot(&state_path, MixerWorkspace::WaveLink) {
                    Ok(Some(wl_snap)) => snapshot_to_startup_state(wl_snap, engine_cfg, false),
                    _ => MixerState::default_studio(),
                }
            };
            let initial = apply_startup_settings(initial, engine_cfg, &settings);
            MixerService::new(initial, audio.clone(), profiles)?
        }
    };
    sync_startup_settings_to_state(&mut settings, &service.state_snapshot());
    let service = Arc::new(service);
    service.set_telemetry_power_mode(settings.low_resource_mode, start_minimized);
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
            .name("audtato-plugin-restore".to_owned())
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
    let (api_settings_tx, api_settings_rx) = if config.headless {
        (None, None)
    } else {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        (Some(tx), Some(rx))
    };
    let backup_store = Arc::new(ApiBackupStore::disk(
        BackupPaths::default_app_paths(),
        api_settings_tx,
    ));
    let bind_addr = config.bind_addr;
    let api_service = service.clone();

    let api_thread = thread::Builder::new()
        .name("audtato-api".to_owned())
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
                if let Err(err) =
                    serve_http_with_backup_store(bind_addr, api_service, backup_store, shutdown)
                        .await
                {
                    error!("embedded HTTP API exited with error: {err}");
                }
            });
        })
        .map_err(|err| {
            audtato::AudTatoError::Internal(format!("failed to spawn API thread: {err}"))
        })?;

    let outcome = if config.headless {
        info!(
            bind_addr = %config.bind_addr,
            backend = audio.backend_name(),
            "audtato running in headless mode (press Ctrl+C to stop)"
        );
        wait_for_ctrl_c();
        flush_mixer_state(&service, &state_path);
        let _ = shutdown_tx.send(());
        Ok(())
    } else {
        audtato::ui::run_app(
            service,
            audio.clone(),
            config,
            settings,
            start_minimized,
            startup_error,
            startup_notice,
            Some(shutdown_tx),
            activate_rx,
            api_settings_rx,
        )
    };

    if let Err(err) = audio.stop() {
        warn!("audio engine stop returned error: {err}");
    }
    if api_thread.join().is_err() {
        warn!("audtato-api thread panicked during shutdown");
    }

    outcome
}

fn init_tracing(filter: &str) {
    let env_filter = EnvFilter::try_new(filter).unwrap_or_else(|_| EnvFilter::new("audtato=info"));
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

    #[test]
    fn startup_settings_preserve_voicemeeter_independent_a2_without_bleed() {
        let cfg = AudioEngineConfig::default();
        let settings = UserSettings {
            secondary_speakers_device_id: Some("spk-dual".into()),
            dual_output_mode: audtato::domain::models::DualOutputMode::Both,
            ..UserSettings::default()
        };

        let mut vm = MixerState::default_studio();
        vm.master.voicemeeter_mode = true;
        vm.master.dual_output_mirror_audition = false;
        vm.master.a2.output_device_id = Some("vm-a2".into());

        let restored_vm = apply_startup_settings(vm, cfg, &settings);
        assert!(restored_vm.master.voicemeeter_mode);
        assert!(!restored_vm.master.dual_output_mirror_audition);
        assert_eq!(
            restored_vm.master.a2.output_device_id.as_deref(),
            Some("vm-a2")
        );

        let normal = apply_startup_settings(MixerState::default_studio(), cfg, &settings);
        assert!(!normal.master.voicemeeter_mode);
        assert!(normal.master.dual_output_mirror_audition);
        assert_eq!(
            normal.master.dual_output_mode,
            audtato::domain::models::DualOutputMode::Both
        );
        assert_eq!(
            normal.master.a2.output_device_id.as_deref(),
            Some("spk-dual")
        );
    }

    #[test]
    fn startup_heals_potato_state_leaked_into_matrix_layout() {
        use audtato::domain::models::Profile;

        let dir = tempfile::tempdir().unwrap();
        let state_path = dir.path().join("state.json");
        let repo = InMemoryProfileRepository::new();

        // User's original Wave Link mix stored in `"Before Voicemeeter Potato"` backup profile.
        let mut original_wl = MixerState::default_studio();
        original_wl.channels[0].name = "Custom Desktop".into();
        original_wl.channels[0].monitor_gain_db = -5.5;
        repo.save_profile(Profile {
            name: "Before Voicemeeter Potato".into(),
            updated_at_ms: 100,
            snapshot: original_wl.to_snapshot(),
        })
        .unwrap();

        // Potato state leaked into state.json while settings.json expects Wave Link Matrix.
        let custom_engine = AudioEngineConfig {
            sample_rate: 96_000,
            buffer_frames: 128,
            exclusive_mode: true,
            safe_buffer_mode: false,
        };
        let mut leaked_potato = MixerState::voicemeeter_potato_preset(&[]);
        leaked_potato.engine = custom_engine;
        leaked_potato.channels[0].monitor_gain_db = -3.0;
        let potato_snap = leaked_potato.to_snapshot();

        let matrix_settings = UserSettings {
            mixer_layout: MixerLayout::Matrix,
            ..UserSettings::default()
        };
        let healed = align_startup_workspace(leaked_potato, &matrix_settings, &state_path, &repo);
        assert!(!healed.master.voicemeeter_mode);
        assert!(healed.master.dual_output_mirror_audition);
        assert_eq!(healed.engine, custom_engine);
        assert_eq!(healed.channels[0].name, "Custom Desktop");
        assert_eq!(healed.channels[0].monitor_gain_db, -5.5);

        // Leaked Potato workspace was preserved into workspace_voicemeeter.json.
        let saved_vm = load_workspace_snapshot(&state_path, MixerWorkspace::Voicemeeter)
            .unwrap()
            .expect("Voicemeeter workspace backed up");
        assert_eq!(saved_vm, potato_snap);

        // If workspace_wavelink.json exists, it takes precedence over backup profiles.
        let mut slot_wl = MixerState::default_studio();
        slot_wl.channels[0].name = "Workspace Slot WL".into();
        save_workspace_snapshot(
            &state_path,
            MixerWorkspace::WaveLink,
            &slot_wl.to_snapshot(),
        )
        .unwrap();
        let mut leaked_again = MixerState::voicemeeter_potato_preset(&[]);
        leaked_again.engine = custom_engine;
        leaked_again.channels[0].monitor_gain_db = -7.5;
        let healed_from_slot =
            align_startup_workspace(leaked_again, &matrix_settings, &state_path, &repo);
        assert_eq!(healed_from_slot.channels[0].name, "Workspace Slot WL");
        assert!(!healed_from_slot.master.voicemeeter_mode);
        assert!(healed_from_slot.master.dual_output_mirror_audition);

        // Reverse alignment: Console layout + voicemeeter_mode=true with Wave Link state.json restores Voicemeeter slot.
        let vm_settings = UserSettings {
            mixer_layout: MixerLayout::Vertical,
            voicemeeter_mode: true,
            ..UserSettings::default()
        };
        let mut wl_saved = MixerState::default_studio();
        wl_saved.channels[0].name = "Live WL".into();
        wl_saved.engine = custom_engine;
        let aligned_vm = align_startup_workspace(wl_saved, &vm_settings, &state_path, &repo);
        assert!(aligned_vm.master.voicemeeter_mode);
        assert!(!aligned_vm.master.dual_output_mirror_audition);
        assert_eq!(aligned_vm.engine, custom_engine);
        assert_eq!(aligned_vm.channels[0].monitor_gain_db, -7.5);
        let backed_up_wl = load_workspace_snapshot(&state_path, MixerWorkspace::WaveLink)
            .unwrap()
            .expect("Wave Link workspace backed up");
        assert_eq!(backed_up_wl.channels[0].name, "Live WL");
    }

    #[test]
    fn sync_startup_settings_to_state_prevents_mode_and_pro_bleed() {
        let mut settings = UserSettings {
            voicemeeter_mode: true,
            mixer_layout: MixerLayout::Vertical,
            pro_mode: true,
            wavelink_pro_mode: Some(false),
            voicemeeter_pro_mode: Some(true),
            ..UserSettings::default()
        };
        let wl_state = MixerState::default_studio();
        sync_startup_settings_to_state(&mut settings, &wl_state);
        assert!(!settings.voicemeeter_mode);
        assert_eq!(settings.mixer_layout, MixerLayout::Matrix);
        assert!(!settings.pro_mode);

        let vm_state = MixerState::voicemeeter_potato_preset(&[]);
        sync_startup_settings_to_state(&mut settings, &vm_state);
        assert!(settings.voicemeeter_mode);
        assert_eq!(settings.mixer_layout, MixerLayout::Vertical);
        assert!(settings.pro_mode);
    }
}
