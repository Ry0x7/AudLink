//! `MixerView` state and controller methods: event-driven service bridge (zero idle
//! polling), actions, persistence, popovers, toasts, text fields, and keyboard handling.
//! Layout and page rendering live in `ui::layout` / `ui::pages`.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    point, prelude::*, px, size, Context, Div, Entity, FocusHandle, KeyDownEvent, MouseButton,
    MouseDownEvent, Pixels, Point, ScrollHandle, SharedString, Task, Window,
};
use tokio::sync::broadcast::error::RecvError;
use tracing::warn;
use uuid::Uuid;

use crate::audio::app_discovery::process_stem;
use crate::audio::app_routing::classify_virtual_sink;
use crate::audio::soundboard::delete_recording as delete_recording_file;
use crate::audio::{list_recordings, DEFAULT_RECORDINGS_DIR};
use crate::config::AppConfig;
use crate::domain::models::{
    AudioAppInfo, AudioDeviceInfo, AudioDirection, AudioEngineConfig, AudioEngineStatus,
    AudioSource, AuditionMode, AuditionTarget, BananaBus, BusPatch, ChannelConfig, ChannelId,
    ChannelKind, ChannelPatch, ChannelState, CustomMixPatch, DspChainConfig, DualOutputMode,
    EndpointAppSession, InputChannelMode, IntellipanConfig, MixColumnId, MixId, MixKind,
    MixerEvent, MixerSnapshot, MixerState, OutputBus, PluginDescriptor, ProfileSummary,
    RecorderStatus, RecordingFileInfo, RecordingSource, SoundPad, SpatialConfig, SpatialMode,
    SpatialPreset, VoicePreset, WavBitDepth, MAX_GAIN_DB, MAX_INPUT_TRIM_DB, MIN_GAIN_DB,
    MIN_INPUT_TRIM_DB,
};
use crate::domain::ports::AudioBackend;
use crate::domain::service::MixerService;
use crate::domain::voicemeeter_import::MAX_VOICEMEETER_XML_BYTES;
use crate::domain::vst_chain_import::MAX_VST_CHAIN_BYTES;
use crate::plugins::scan_plugins;
use crate::system::backup::{
    apply_backup_to_service, build_app_backup, detect_legacy_installations, format_import_summary,
    read_backup_file, read_backup_from_data_dir, write_backup_file, AppBackup, BackupImportSummary,
    ImportSourceKind, LegacyAppInstallation,
};
use crate::system::hotkeys::{format_hotkey_label, gpui_key_to_vk, GlobalHotkeyManager};
use crate::system::settings::{
    current_unix_secs, default_keybinds, default_settings_path, save_settings, AccentColor,
    HotkeyAction, KeybindEntry, MixerLayout, PotatoAppsDisplay, SpectrumSource, SpectrumStyle,
    SupportPromptAction, ThemeId, UserSettings, GITHUB_SPONSORS_URL, HOTKEY_MOD_ALT,
    HOTKEY_MOD_CTRL, HOTKEY_MOD_SHIFT, HOTKEY_MOD_WIN, KOFI_URL,
};
use crate::system::startup::{cleanup_legacy_startup_entries, set_startup_enabled};
use crate::system::state_store::{
    default_state_path, flush_mixer_state, load_workspace_snapshot, save_workspace_snapshot,
    MixerWorkspace,
};
use crate::system::updater::ReleaseInfo;
use crate::system::voicemeeter::detect_voicemeeter_xml_paths;
use crate::ui::components::app_avatar::{
    clear_negative_process_cache, render_image_for_process, snapshot_window_titles,
};
use crate::ui::components::controls::{ActivePointerDrag, SliderInput, TextFieldId};
use crate::ui::components::live_meters::{MeterStore, MeterViewCache};
use crate::ui::design::theme::{parse_hex_color, Appearance, Palette};
use crate::ui::design::tokens::{
    FULL_WINDOW_HEIGHT_PX, FULL_WINDOW_WIDTH_PX, MINI_WINDOW_HEIGHT_PX, MINI_WINDOW_WIDTH_PX,
    SIDEBAR_COLLAPSED_PX, SIDEBAR_WIDTH_PX,
};
use crate::ui::model::{
    channel_kind_label, map_keystroke_to_action, prefs_path, ratio_to_gain_db, unique_name,
    NavPage, ShortcutAction, UiMode, UiPrefs,
};
use crate::ui::overlays::fx_sheet::FxTab;
use crate::ui::overlays::help_guide::HelpTab;
use crate::ui::overlays::onboarding::OnboardingState;
use crate::ui::overlays::popovers::{
    AddChannelTab, BuiltinEffectKind, EffectsPopoverFilter, MatrixMixTarget, PopoverKind,
    SourcePickerTab, Toast, ToastKind,
};
use crate::ui::pages::effects::PluginFormatFilter;
use crate::ui::pages::settings::SettingsTab;
use crate::ui::{next_audition_mode, next_dual_output_mode};

/// Viewport width threshold where the sidebar automatically expands to its `224px` labeled rail.
pub(crate) const SIDEBAR_AUTO_EXPAND_MIN_PX: f32 = 1360.0;

/// Effective sidebar collapsed state: manual user override always wins; otherwise expands on wide
/// windows (`>= 1360px`) and collapses to the slim `56px` icon rail on compact windows.
pub(crate) fn effective_sidebar_collapsed(
    sidebar_override: Option<bool>,
    viewport_width_px: f32,
) -> bool {
    sidebar_override
        .unwrap_or(!viewport_width_px.is_finite() || viewport_width_px < SIDEBAR_AUTO_EXPAND_MIN_PX)
}

/// Effective sidebar width in logical pixels (`56.0` collapsed vs `224.0` expanded).
pub(crate) fn effective_sidebar_width(
    sidebar_override: Option<bool>,
    viewport_width_px: f32,
) -> f32 {
    if effective_sidebar_collapsed(sidebar_override, viewport_width_px) {
        SIDEBAR_COLLAPSED_PX
    } else {
        SIDEBAR_WIDTH_PX
    }
}

/// Clamps a scroll offset along one axis to `[-max_offset, 0.0]`.
pub(crate) fn clamp_scroll_axis(current: f32, delta: f32, max_offset: f32) -> f32 {
    if !current.is_finite() || !delta.is_finite() || !max_offset.is_finite() || max_offset <= 0.0 {
        return 0.0;
    }
    (current + delta).clamp(-max_offset, 0.0)
}

/// Clamps a vertical `ScrollHandle` cleanly to `[-max_offset.y, 0.0]`.
pub(crate) fn clamp_scroll_y(handle: &ScrollHandle) {
    let max_y = f32::from(handle.max_offset().y).max(0.0);
    let cur = handle.offset();
    let clamped = clamp_scroll_axis(f32::from(cur.y), 0.0, max_y);
    if (clamped - f32::from(cur.y)).abs() > 0.01 {
        handle.set_offset(point(cur.x, px(clamped)));
    }
}

/// Shifts and clamps a horizontal `ScrollHandle` cleanly to `[-max_offset.x, 0.0]`.
pub(crate) fn shift_scroll_x(handle: &ScrollHandle, delta_px: f32) {
    let max_x = f32::from(handle.max_offset().x).max(0.0);
    let cur = handle.offset();
    let clamped = clamp_scroll_axis(f32::from(cur.x), delta_px, max_x);
    if (clamped - f32::from(cur.x)).abs() > 0.01 {
        handle.set_offset(point(px(clamped), cur.y));
    }
}

/// Sets a horizontal `ScrollHandle` to an absolute offset in `[-max_x, 0.0]`, falling back to
/// `fallback_max_x` if GPUI has not yet painted the scroll container's bounds.
pub(crate) fn set_scroll_x(handle: &ScrollHandle, target_x: f32, fallback_max_x: f32) {
    let measured = f32::from(handle.max_offset().x).max(0.0);
    let max_x = if measured > 0.5 {
        measured
    } else {
        fallback_max_x.max(0.0)
    };
    let cur = handle.offset();
    let clamped = clamp_scroll_axis(0.0, target_x, max_x);
    if (clamped - f32::from(cur.x)).abs() > 0.01 {
        handle.set_offset(point(px(clamped), cur.y));
    }
}

/// Converts GPUI modifier flags into Win32 global hotkey modifier bits.
pub(crate) fn gpui_modifiers_to_hotkey_mask(mods: &gpui::Modifiers) -> u32 {
    let mut mask = 0u32;
    if mods.alt {
        mask |= HOTKEY_MOD_ALT;
    }
    if mods.control {
        mask |= HOTKEY_MOD_CTRL;
    }
    if mods.shift {
        mask |= HOTKEY_MOD_SHIFT;
    }
    if mods.platform {
        mask |= HOTKEY_MOD_WIN;
    }
    mask
}

/// True only while viewing the visible, non-mini Vertical Potato Mixer page.
pub(crate) fn should_poll_potato_sessions(
    voicemeeter_mode: bool,
    active_page: NavPage,
    mini_mode: bool,
    ui_hidden: bool,
    layout: MixerLayout,
) -> bool {
    voicemeeter_mode
        && active_page == NavPage::Mixer
        && !mini_mode
        && !ui_hidden
        && layout == MixerLayout::Vertical
}

/// Immediately updates cached per-app session volumes on the UI snapshot for zero-latency drags.
pub(crate) fn apply_optimistic_session_volume(
    sessions: &mut [EndpointAppSession],
    endpoint_id: &str,
    process_name: &str,
    volume: f32,
) -> bool {
    if !volume.is_finite() {
        return false;
    }
    let vol = volume.clamp(0.0, 1.0);
    let target_stem = process_stem(process_name);
    if target_stem.is_empty() {
        return false;
    }
    let mut matched = false;
    for s in sessions.iter_mut() {
        if s.endpoint_id == endpoint_id && process_stem(&s.process_name) == target_stem {
            s.volume = vol;
            matched = true;
        }
    }
    matched
}

/// Flips mute across matching cached endpoint sessions and returns the target mute state.
pub(crate) fn toggle_optimistic_session_mute(
    sessions: &mut [EndpointAppSession],
    endpoint_id: &str,
    process_name: &str,
) -> Option<bool> {
    let target_stem = process_stem(process_name);
    if target_stem.is_empty() {
        return None;
    }
    let current = sessions
        .iter()
        .find(|s| s.endpoint_id == endpoint_id && process_stem(&s.process_name) == target_stem)
        .map(|s| s.muted)?;
    let next = !current;
    for s in sessions.iter_mut() {
        if s.endpoint_id == endpoint_id && process_stem(&s.process_name) == target_stem {
            s.muted = next;
        }
    }
    Some(next)
}

/// Main GPUI studio console entity.
/// Settings → App Updates state machine (one check per click / launch).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available(ReleaseInfo),
    Installing,
    Failed(String),
}

/// Filter for Routing -> Output Mixes (`All`, `Hardware`, or `Virtual`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum MixKindFilter {
    #[default]
    All,
    Hardware,
    Virtual,
}

pub struct MixerView {
    pub(crate) service: Arc<MixerService>,
    pub(crate) audio: Arc<dyn AudioBackend>,
    pub(crate) config: AppConfig,
    pub(crate) state: MixerState,
    pub(crate) devices: Vec<AudioDeviceInfo>,
    pub(crate) profiles: Vec<ProfileSummary>,
    pub(crate) meter_store: Entity<MeterStore>,
    pub(crate) meter_cache: MeterViewCache,
    pub(crate) engine_status: AudioEngineStatus,
    pub(crate) selected_channel: Option<ChannelId>,
    pub(crate) prefs: UiPrefs,
    pub(crate) settings: UserSettings,
    settings_path: PathBuf,
    tray_available: bool,
    close_to_tray_flag: Rc<Cell<bool>>,
    hotkeys: Option<Arc<GlobalHotkeyManager>>,
    pub(crate) recording_hotkey: Option<HotkeyAction>,
    window_hwnd: Rc<Cell<isize>>,
    ui_shows_meters: Rc<Cell<bool>>,
    eco_mode: Rc<Cell<bool>>,
    ui_hidden: Rc<Cell<bool>>,
    pub(crate) diagnostic_banner_dismissed: bool,
    pub(crate) support_banner_visible: bool,
    pub(crate) separating_apps: bool,

    // Dedicated scroll handles for horizontal channel deck, matrix view & isolated modals/lists
    pub(crate) channel_deck_scroll: ScrollHandle,
    pub(crate) matrix_mix_scroll: ScrollHandle,
    pub(crate) matrix_page_scroll: ScrollHandle,
    pub(crate) popover_scroll: ScrollHandle,
    pub(crate) wizard_scroll: ScrollHandle,
    pub(crate) fx_sheet_scroll: ScrollHandle,
    pub(crate) apps_modal_scroll: ScrollHandle,
    pub(crate) plugin_catalog_scroll: ScrollHandle,
    pub(crate) help_scroll: ScrollHandle,

    // Navigation, Mini Mode & finite transition nonces
    pub(crate) active_page: NavPage,
    pub(crate) sidebar_override: Option<bool>,
    pub(crate) mini_mode: bool,
    pub(crate) mini_show_empty: bool,
    pub(crate) page_nonce: u64,
    pub(crate) popover_nonce: u64,
    pub(crate) sheet_nonce: u64,

    // Overlays & modals
    pub(crate) popover: Option<(PopoverKind, Point<Pixels>)>,
    pub(crate) fx_sheet: Option<(ChannelId, FxTab)>,
    pub(crate) apps_modal_channel: Option<ChannelId>,
    pub(crate) onboarding: Option<OnboardingState>,
    /// `Some(tab)` while the `?` / F1 Guide overlay is open.
    pub(crate) help: Option<HelpTab>,
    /// Last dark theme, restored by the header dark/light flip.
    pub(crate) last_dark_theme: Option<ThemeId>,
    pub(crate) toasts: Vec<Toast>,
    pub(crate) source_picker_tab: SourcePickerTab,
    pub(crate) add_channel_tab: AddChannelTab,

    // Running apps discovery (background executor)
    pub(crate) audio_apps: Vec<AudioAppInfo>,
    pub(crate) endpoint_sessions: Vec<EndpointAppSession>,
    pub(crate) window_titles: HashMap<u32, String>,
    pub(crate) loading_apps: bool,
    sessions_refresh_in_flight: bool,
    sessions_mutation_epoch: u64,
    pub(crate) apps_nonce: u64,

    // Recorder & library
    pub(crate) recorder: RecorderStatus,
    pub(crate) record_source: RecordingSource,
    pub(crate) record_bit_depth: WavBitDepth,
    pub(crate) recordings: Vec<RecordingFileInfo>,
    pub(crate) previewing_recording: Option<String>,

    // Soundboard
    pub(crate) sound_pads: Vec<SoundPad>,
    pub(crate) pad_form_open: bool,
    pub(crate) pad_name_draft: String,
    pub(crate) pad_path_draft: String,
    pub(crate) pad_color_draft: String,
    pub(crate) flashing_pad_id: Option<String>,
    pub(crate) pad_flash_nonce: u64,

    // Effects & VST/CLAP plugin rack
    pub(crate) effects_channel: Option<ChannelId>,
    pub(crate) selected_eq_band: usize,
    pub(crate) plugin_catalog: Option<Vec<PluginDescriptor>>,
    pub(crate) plugin_picker_open: bool,
    pub(crate) plugin_format_filter: PluginFormatFilter,
    pub(crate) effects_popover_filter: EffectsPopoverFilter,
    pub(crate) scanning_plugins: bool,
    pub(crate) scan_nonce: u64,
    plugin_auto_scanned: bool,

    // Routing & Settings drafts
    pub(crate) new_mix_name_draft: String,
    pub(crate) new_mix_kind: MixKind,
    pub(crate) mix_list_filter: MixKindFilter,
    pub(crate) settings_tab: SettingsTab,
    pub(crate) draft_sample_rate: u32,
    pub(crate) draft_buffer_frames: u32,
    pub(crate) draft_exclusive_mode: bool,
    pub(crate) draft_safe_buffer_mode: bool,
    pub(crate) vst_path_draft: String,
    pub(crate) detected_voicemeeter_xmls: Vec<PathBuf>,
    pub(crate) detected_legacy_installs: Vec<LegacyAppInstallation>,

    // Single-line text input state
    pub(crate) focused_field: Option<TextFieldId>,
    pub(crate) source_search: String,
    pub(crate) plugin_search: String,
    pub(crate) rename_draft: String,

    pub(crate) update_status: UpdateStatus,
    next_toast_id: u64,
    pub(crate) focus_handle: FocusHandle,
    _event_task: Task<()>,
    _rec_task: Option<Task<()>>,
    _sessions_task: Option<Task<()>>,
    pub(crate) active_drag: Option<ActivePointerDrag>,
}

impl MixerView {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        service: Arc<MixerService>,
        audio: Arc<dyn AudioBackend>,
        config: AppConfig,
        settings: UserSettings,
        tray_available: bool,
        close_to_tray_flag: Rc<Cell<bool>>,
        window_hwnd: Rc<Cell<isize>>,
        hotkeys: Option<Arc<GlobalHotkeyManager>>,
        startup_error: Option<String>,
        startup_notice: Option<String>,
        mut api_settings_rx: Option<tokio::sync::mpsc::UnboundedReceiver<UserSettings>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let state = service.state_snapshot();
        let (devices, device_err) = match service.list_devices() {
            Ok(list) => (list, None),
            Err(err) => (Vec::new(), Some(err.to_string())),
        };
        let profiles = service.list_profiles().unwrap_or_default();
        let meters = service.meter_snapshot();
        let engine_status = service.engine_status();
        let recorder = service.recorder_status();
        let sound_pads = service.sound_pads();
        let plugin_catalog = service.plugin_catalog();
        let selected_channel = state.channels.iter().find(|c| !c.hidden).map(|c| c.id);

        let mut settings = settings;
        let active_vm = state.master.voicemeeter_mode;
        settings.voicemeeter_mode = active_vm;
        if active_vm {
            settings.set_mixer_layout(MixerLayout::Vertical);
        } else if settings.effective_mixer_layout() != MixerLayout::Matrix {
            settings.set_mixer_layout(MixerLayout::Matrix);
        }
        let effective_pro = settings.effective_pro_mode(active_vm);
        settings.pro_mode = effective_pro;

        let prefs = UiPrefs {
            appearance: if settings.effective_theme().is_dark() {
                Appearance::Dark
            } else {
                Appearance::Light
            },
            ui_mode: if effective_pro {
                UiMode::Pro
            } else {
                UiMode::Simple
            },
        };
        close_to_tray_flag.set(settings.close_to_tray);

        let show_onboarding = !settings.onboarding_completed;
        let onboarding = show_onboarding
            .then(|| OnboardingState::new(&devices, &state, prefs.ui_mode, &settings));

        let settings_path = default_settings_path();
        settings.support_prompt.record_launch();
        let _ = save_settings(&settings_path, &settings);
        let support_banner_visible =
            onboarding.is_none() && settings.support_prompt.should_show(current_unix_secs());

        let rec_dir = if !recorder.recordings_dir.trim().is_empty() {
            PathBuf::from(&recorder.recordings_dir)
        } else {
            PathBuf::from(DEFAULT_RECORDINGS_DIR)
        };
        let recordings = list_recordings(&rec_dir);

        let initial_palette =
            Palette::for_theme_and_accent(settings.effective_theme(), settings.accent_color);
        let initial_hidden =
            crate::ui::window_render_tier(window_hwnd.get()) == crate::ui::WindowRenderTier::Hidden;
        let ui_shows_meters = Rc::new(Cell::new(onboarding.is_none()));
        let eco_mode = Rc::new(Cell::new(settings.low_resource_mode));
        let ui_hidden = Rc::new(Cell::new(initial_hidden));

        let meter_store = cx.new(|_| {
            let mut store = MeterStore::new(meters, initial_palette);
            store.set_eco_mode(settings.low_resource_mode);
            store.attach_telemetry_wake(service.clone(), window_hwnd.clone(), ui_hidden.clone());
            store
        });
        let meter_cache = MeterViewCache::new(meter_store.clone(), cx);
        service.set_telemetry_power_mode(settings.low_resource_mode, initial_hidden);

        // Single zero-idle-poll listener awaiting domain broadcasts and active meter updates.
        // Incoming 60 Hz meter updates notify ONLY `meter_store` (mounted leaf meter & spectrum
        // canvases), so `MixerView::render` never runs on meter ticks — zero full-window DOM
        // rebuilds, zero hover/click flicker, and zero D3D11 frames when hidden or silent.
        let mut event_rx = service.subscribe_events();
        let mut meter_rx = service.subscribe_meters();
        let hwnd_for_meters = window_hwnd.clone();
        let service_for_events = service.clone();
        let ui_shows_meters_for_events = ui_shows_meters.clone();
        let eco_mode_for_events = eco_mode.clone();
        let ui_hidden_for_events = ui_hidden.clone();
        let event_task = cx.spawn(async move |this, cx| {
            let mut events_open = true;
            let mut meters_open = true;
            let mut settings_open = api_settings_rx.is_some();
            let mut last_meter_notify = std::time::Instant::now()
                .checked_sub(Duration::from_secs(1))
                .unwrap_or_else(std::time::Instant::now);
            while events_open || meters_open || settings_open {
                tokio::select! {
                    ev = event_rx.recv(), if events_open => {
                        let alive = match ev {
                            Ok(event) => this.update(cx, |view, cx| {
                                view.apply_event(event);
                                view.sync_sessions_poll_timer(cx);
                                view.sync_meter_store(cx);
                                cx.notify();
                            }).is_ok(),
                            Err(RecvError::Lagged(_)) => this.update(cx, |view, cx| {
                                view.refresh_all();
                                view.sync_sessions_poll_timer(cx);
                                view.sync_meter_store(cx);
                                cx.notify();
                            }).is_ok(),
                            Err(RecvError::Closed) => {
                                events_open = false;
                                true
                            }
                        };
                        if !alive {
                            break;
                        }
                    }
                    incoming = recv_optional_settings(&mut api_settings_rx), if settings_open => {
                        let alive = match incoming {
                            Some(next_settings) => this.update(cx, |view, cx| {
                                view.apply_imported_user_settings_live(next_settings, cx);
                            }).is_ok(),
                            None => {
                                settings_open = false;
                                true
                            }
                        };
                        if !alive {
                            break;
                        }
                    }
                    changed = meter_rx.changed(), if meters_open => {
                        if changed.is_err() {
                            meters_open = false;
                            continue;
                        }
                        let tier = crate::ui::window_render_tier(hwnd_for_meters.get());
                        let eco = eco_mode_for_events.get();
                        let is_hidden = tier == crate::ui::WindowRenderTier::Hidden;
                        if is_hidden != ui_hidden_for_events.get() {
                            ui_hidden_for_events.set(is_hidden);
                            service_for_events.set_telemetry_power_mode(eco, is_hidden);
                        }
                        if is_hidden || !ui_shows_meters_for_events.get() {
                            // Drain the watch flag without cloning MeterSnapshot or waking GPUI / D3D11.
                            let _ = meter_rx.borrow_and_update();
                            continue;
                        }
                        let min_interval = match (eco, tier) {
                            (true, crate::ui::WindowRenderTier::Background) => Duration::from_millis(150),
                            (true, crate::ui::WindowRenderTier::Foreground) => Duration::from_millis(66),
                            (false, crate::ui::WindowRenderTier::Background) => Duration::from_millis(48),
                            (false, crate::ui::WindowRenderTier::Foreground) => Duration::from_millis(14),
                            (_, crate::ui::WindowRenderTier::Hidden) => unreachable!(),
                        };
                        if last_meter_notify.elapsed() < min_interval {
                            let is_silent = {
                                let cur = meter_rx.borrow();
                                cur.monitor_master.peak_left_db <= -60.0
                                    && cur.monitor_master.peak_right_db <= -60.0
                                    && cur.stream_master.peak_left_db <= -60.0
                                    && cur.stream_master.peak_right_db <= -60.0
                                    && cur.custom_mix_meters.iter().all(|m| {
                                        m.reading.peak_left_db <= -60.0
                                            && m.reading.peak_right_db <= -60.0
                                    })
                                    && cur.channels.iter().all(|c| {
                                        c.reading.peak_left_db <= -60.0
                                            && c.reading.peak_right_db <= -60.0
                                    })
                            };
                            if !is_silent {
                                let _ = meter_rx.borrow_and_update();
                                continue;
                            }
                        }
                        let snapshot = meter_rx.borrow_and_update().clone();
                        last_meter_notify = std::time::Instant::now();
                        let alive = this.update(cx, |view, cx| {
                            if view.should_poll_endpoint_sessions() && view._sessions_task.is_none() {
                                view.refresh_endpoint_sessions(cx);
                                view.sync_sessions_poll_timer(cx);
                            }
                            let visible = view.shows_meters();
                            view.meter_store.update(cx, |store, cx| {
                                store.update_snapshot(snapshot);
                                if visible {
                                    cx.notify();
                                }
                            });
                        }).is_ok();
                        if !alive {
                            break;
                        }
                    }
                }
            }
        });

        let draft_sample_rate = engine_status.sample_rate;
        let draft_buffer_frames = engine_status.buffer_frames;
        let draft_exclusive_mode = settings.exclusive_mode;
        let draft_safe_buffer_mode = settings.safe_buffer_mode;
        let mini_mode = settings.mini_mode;
        let detected_voicemeeter_xmls = detect_voicemeeter_xml_paths();
        let detected_legacy_installs = detect_legacy_installations();

        let mut view = Self {
            service,
            audio,
            config,
            state,
            devices,
            profiles,
            meter_store,
            meter_cache,
            engine_status,
            selected_channel,
            prefs,
            settings,
            settings_path,
            tray_available,
            close_to_tray_flag,
            hotkeys,
            recording_hotkey: None,
            window_hwnd,
            ui_shows_meters,
            eco_mode,
            ui_hidden,
            diagnostic_banner_dismissed: false,
            support_banner_visible,
            separating_apps: false,
            channel_deck_scroll: ScrollHandle::new(),
            matrix_mix_scroll: ScrollHandle::new(),
            matrix_page_scroll: ScrollHandle::new(),
            popover_scroll: ScrollHandle::new(),
            wizard_scroll: ScrollHandle::new(),
            fx_sheet_scroll: ScrollHandle::new(),
            apps_modal_scroll: ScrollHandle::new(),
            plugin_catalog_scroll: ScrollHandle::new(),
            help_scroll: ScrollHandle::new(),
            active_page: NavPage::Mixer,
            sidebar_override: None,
            mini_mode,
            mini_show_empty: false,
            page_nonce: 0,
            popover_nonce: 0,
            sheet_nonce: 0,
            popover: None,
            fx_sheet: None,
            apps_modal_channel: None,
            onboarding,
            help: None,
            last_dark_theme: None,
            toasts: Vec::new(),
            source_picker_tab: SourcePickerTab::RunningApps,
            add_channel_tab: AddChannelTab::RunningApp,
            audio_apps: Vec::new(),
            endpoint_sessions: Vec::new(),
            window_titles: HashMap::new(),
            loading_apps: false,
            sessions_refresh_in_flight: false,
            sessions_mutation_epoch: 0,
            apps_nonce: 0,
            record_source: recorder.source,
            record_bit_depth: recorder.bit_depth,
            recorder,
            recordings,
            previewing_recording: None,
            sound_pads,
            pad_form_open: false,
            pad_name_draft: String::new(),
            pad_path_draft: String::new(),
            pad_color_draft: "#0A84FF".to_owned(),
            flashing_pad_id: None,
            pad_flash_nonce: 0,
            effects_channel: selected_channel,
            selected_eq_band: 0,
            plugin_catalog,
            plugin_picker_open: false,
            plugin_format_filter: PluginFormatFilter::All,
            effects_popover_filter: EffectsPopoverFilter::All,
            scanning_plugins: false,
            scan_nonce: 0,
            plugin_auto_scanned: false,
            new_mix_name_draft: String::new(),
            new_mix_kind: MixKind::Hardware,
            mix_list_filter: MixKindFilter::All,
            settings_tab: SettingsTab::All,
            draft_sample_rate,
            draft_buffer_frames,
            draft_exclusive_mode,
            draft_safe_buffer_mode,
            vst_path_draft: String::new(),
            detected_voicemeeter_xmls,
            detected_legacy_installs,
            focused_field: None,
            source_search: String::new(),
            plugin_search: String::new(),
            rename_draft: String::new(),
            update_status: UpdateStatus::Idle,
            next_toast_id: 0,
            focus_handle: cx.focus_handle(),
            _event_task: event_task,
            _rec_task: None,
            _sessions_task: None,
            active_drag: None,
        };
        if let Some(err) = startup_error.or(device_err) {
            view.push_toast(err, ToastKind::Error, cx);
        } else if let Some(notice) = startup_notice {
            view.push_toast(notice, ToastKind::Success, cx);
        }
        if view.recorder.is_recording {
            view.sync_recorder_timer(cx);
        }
        if view.settings.auto_update {
            view.check_for_updates(cx);
        }
        view.sync_meter_visibility_flag();
        if !view.state.master.voicemeeter_mode
            && view.settings.auto_separate_apps_on_launch
            && view.onboarding.is_none()
        {
            view.auto_separate_running_apps(cx);
        }
        view.refresh_endpoint_sessions(cx);
        view.sync_sessions_poll_timer(cx);
        view.sync_selected_spectrum_channel();
        view.sync_meter_store(cx);
        view
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.sync_telemetry_visibility();
        self.focus_handle.clone()
    }

    pub(crate) fn palette(&self) -> Palette {
        Palette::for_theme_and_accent(self.settings.effective_theme(), self.settings.accent_color)
    }

    pub(crate) fn is_dark(&self) -> bool {
        self.settings.effective_theme().is_dark()
    }

    pub(crate) fn reset_popover_scroll(&self) {
        self.popover_scroll.set_offset(point(px(0.0), px(0.0)));
    }

    pub(crate) fn reset_wizard_scroll(&self) {
        self.wizard_scroll.set_offset(point(px(0.0), px(0.0)));
    }

    pub(crate) fn reset_fx_sheet_scroll(&self) {
        self.fx_sheet_scroll.set_offset(point(px(0.0), px(0.0)));
    }

    pub(crate) fn is_pro(&self) -> bool {
        self.prefs.ui_mode == UiMode::Pro
    }

    /// Resolved output device ID currently driving `A1` (primary listening mix), falling back to Windows default.
    pub(crate) fn resolved_primary_output_id(&self) -> Option<&str> {
        let default_out = self
            .devices
            .iter()
            .find(|d| d.direction == AudioDirection::Output && d.is_default)
            .map(|d| d.id.as_str());
        self.state
            .master
            .monitor
            .output_device_id
            .as_deref()
            .filter(|s| !s.is_empty())
            .or(default_out)
    }

    /// True when Dual Physical Output (Headset/IEM + Speakers) is active and A2 has a distinct,
    /// currently connected output device.
    pub(crate) fn has_secondary_speakers(&self) -> bool {
        if !self.state.master.dual_output_mirror_audition {
            return false;
        }
        let Some(a2_id) = self
            .state
            .master
            .a2
            .output_device_id
            .as_deref()
            .filter(|s| !s.is_empty())
        else {
            return false;
        };
        let connected = self
            .devices
            .iter()
            .any(|d| d.direction == AudioDirection::Output && d.id == a2_id);
        connected && self.resolved_primary_output_id() != Some(a2_id)
    }

    /// Zero-COM check matching `MixerService::monitor_and_stream_share_device()` for Discord echo guard.
    pub(crate) fn monitor_and_stream_share_device(&self) -> bool {
        let default_out = self
            .devices
            .iter()
            .find(|d| d.direction == AudioDirection::Output && d.is_default)
            .map(|d| d.id.as_str());
        self.state.monitor_and_stream_share_device(default_out)
    }

    /// Keeps `service.set_selected_spectrum_channel` synced strictly while viewing Effects & Plugins
    /// or while the Potato Studio Dock spectrum is set to inspect the selected strip.
    pub(crate) fn sync_selected_spectrum_channel(&mut self) {
        let want = if !self.mini_mode && self.active_page == NavPage::Effects {
            self.active_effects_channel().map(|c| c.id)
        } else if !self.mini_mode
            && self.active_page == NavPage::Mixer
            && self.state.master.voicemeeter_mode
            && self.settings.potato_studio_dock
            && self.settings.potato_spectrum_source == SpectrumSource::Selected
        {
            self.selected_channel
                .and_then(|id| self.channel(id).map(|c| c.id))
                .or_else(|| self.state.channels.first().map(|c| c.id))
        } else {
            None
        };
        if self.state.selected_spectrum_channel != want
            && self.service.set_selected_spectrum_channel(want).is_ok()
        {
            self.state.selected_spectrum_channel = want;
        }
    }

    pub(crate) fn select_effects_channel(&mut self, id: ChannelId, cx: &mut Context<Self>) {
        self.effects_channel = Some(id);
        self.selected_channel = Some(id);
        self.sync_selected_spectrum_channel();
        self.sync_meter_store(cx);
        cx.notify();
    }

    // --- Navigation, Mini Mode & Window Controls ---

    pub(crate) fn navigate(&mut self, page: NavPage, cx: &mut Context<Self>) {
        if self.active_page != page {
            self.active_page = page;
            self.page_nonce = self.page_nonce.wrapping_add(1);
            self.popover = None;
            self.apps_modal_channel = None;
            self.focused_field = None;
            self.recording_hotkey = None;
            self.active_drag = None;
            match page {
                NavPage::Soundboard => {
                    self.sound_pads = self.service.sound_pads();
                }
                NavPage::Recorder => {
                    self.recorder = self.service.recorder_status();
                    self.recordings = list_recordings(&self.recordings_dir());
                }
                NavPage::Effects => {
                    if self.effects_channel.is_none() {
                        self.effects_channel = self.selected_channel;
                    }
                    if self.plugin_catalog.is_none()
                        && !self.scanning_plugins
                        && !self.plugin_auto_scanned
                    {
                        self.plugin_auto_scanned = true;
                        self.scan_plugins_async(cx);
                    }
                }
                NavPage::Routing => {
                    self.refresh_devices_quiet();
                }
                NavPage::Mixer | NavPage::Settings => {}
            }
            self.sync_selected_spectrum_channel();
            self.sync_meter_visibility_flag();
            self.sync_sessions_poll_timer(cx);
            if page == NavPage::Mixer && self.should_poll_endpoint_sessions() {
                self.refresh_endpoint_sessions(cx);
            }
            self.sync_meter_store(cx);
            cx.notify();
        }
    }

    pub(crate) fn open_effects_for_channel(&mut self, id: ChannelId, cx: &mut Context<Self>) {
        self.selected_channel = Some(id);
        self.effects_channel = Some(id);
        self.navigate(NavPage::Effects, cx);
        self.sync_selected_spectrum_channel();
    }

    pub(crate) fn is_sidebar_collapsed(&self, window: &Window) -> bool {
        effective_sidebar_collapsed(
            self.sidebar_override,
            f32::from(window.viewport_size().width),
        )
    }

    pub(crate) fn sidebar_width(&self, window: &Window) -> f32 {
        effective_sidebar_width(
            self.sidebar_override,
            f32::from(window.viewport_size().width),
        )
    }

    pub(crate) fn toggle_sidebar(&mut self, window: &Window, cx: &mut Context<Self>) {
        let effective = self.is_sidebar_collapsed(window);
        self.sidebar_override = Some(!effective);
        cx.notify();
    }

    pub(crate) fn toggle_mini_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.mini_mode = !self.mini_mode;
        self.popover = None;
        self.fx_sheet = None;
        self.apps_modal_channel = None;
        self.focused_field = None;
        self.active_drag = None;
        self.settings.mini_mode = self.mini_mode;
        self.save_user_settings();
        self.sync_selected_spectrum_channel();

        let target = if self.mini_mode {
            size(px(MINI_WINDOW_WIDTH_PX), px(MINI_WINDOW_HEIGHT_PX))
        } else {
            size(px(FULL_WINDOW_WIDTH_PX), px(FULL_WINDOW_HEIGHT_PX))
        };
        crate::ui::sync_window_mini_mode(window, self.mini_mode);
        window.resize(target);
        self.sync_meter_visibility_flag();
        self.sync_sessions_poll_timer(cx);
        self.sync_meter_store(cx);
        cx.notify();
    }

    pub(crate) fn handle_minimize(&mut self, window: &mut Window, _cx: &mut Context<Self>) {
        self.ui_hidden.set(true);
        self._sessions_task = None;
        self.service
            .set_telemetry_power_mode(self.eco_mode.get(), true);
        if self.settings.minimize_to_tray && self.tray_available {
            crate::ui::hide_window_to_tray(window);
        } else {
            crate::ui::minimize_window_to_taskbar(window);
        }
    }

    pub(crate) fn handle_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.close_to_tray && self.tray_available {
            self.ui_hidden.set(true);
            self._sessions_task = None;
            self.service
                .set_telemetry_power_mode(self.eco_mode.get(), true);
            crate::ui::hide_window_to_tray(window);
        } else {
            cx.quit();
        }
    }

    // --- State sync ---

    fn apply_event(&mut self, event: MixerEvent) {
        match event {
            MixerEvent::StateUpdated { state, .. } => {
                self.state = *state;
                self.engine_status = self.service.engine_status();
                self.sound_pads = self.service.sound_pads();
                if let Ok(profiles) = self.service.list_profiles() {
                    self.profiles = profiles;
                }
            }
            MixerEvent::ChannelCreated { revision, channel } => {
                self.state.revision = revision;
                if !self.state.channels.iter().any(|c| c.id == channel.id) {
                    self.state.channels.push(*channel);
                }
            }
            MixerEvent::ChannelUpdated { revision, channel } => {
                self.state.revision = revision;
                if let Some(slot) = self.state.channels.iter_mut().find(|c| c.id == channel.id) {
                    *slot = *channel;
                }
            }
            MixerEvent::ChannelDeleted {
                revision,
                channel_id,
            } => {
                self.state.revision = revision;
                self.state.channels.retain(|c| c.id != channel_id);
            }
            MixerEvent::ChannelsReordered { .. } | MixerEvent::ProfileActivated { .. } => {
                self.state = self.service.state_snapshot();
                self.profiles = self.service.list_profiles().unwrap_or_default();
            }
            MixerEvent::MasterUpdated { revision, master } => {
                self.state.revision = revision;
                self.state.master = *master;
            }
            MixerEvent::DevicesChanged { devices } => self.devices = devices,
        }
        self.ensure_valid_selection();
    }

    fn refresh_all(&mut self) {
        self.state = self.service.state_snapshot();
        self.refresh_devices_quiet();
        if let Ok(profiles) = self.service.list_profiles() {
            self.profiles = profiles;
        }
        self.sound_pads = self.service.sound_pads();
        self.engine_status = self.service.engine_status();
        self.ensure_valid_selection();
    }

    pub(crate) fn sync_from_service(&mut self, cx: &mut Context<Self>) {
        self.refresh_all();
        self.sync_meter_store(cx);
        cx.notify();
    }

    /// Reads a Voicemeeter `.xml` file off the UI thread (max 2 MiB), imports it into a new
    /// profile (preserving the live mix in `"Before Voicemeeter Import"`), persists settings/state,
    /// and shows a summary toast. Extra A2/A3/B2/A4/A5/B3 buses import as Custom Mixes.
    pub(crate) fn import_voicemeeter_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let state_path = default_state_path();
        if !self.state.master.voicemeeter_mode {
            if let Err(err) = save_workspace_snapshot(
                &state_path,
                MixerWorkspace::WaveLink,
                &self.state.to_snapshot(),
            ) {
                warn!("could not save Wave Link workspace before Voicemeeter import: {err}");
            }
            self.settings.wavelink_pro_mode = Some(self.settings.pro_mode);
        }
        let service = self.service.clone();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let result = bg
                .spawn(async move {
                    let meta = std::fs::metadata(&path)
                        .map_err(|e| format!("Could not read {}: {e}", path.display()))?;
                    if meta.len() > MAX_VOICEMEETER_XML_BYTES as u64 {
                        return Err("Voicemeeter XML file is too large (max 2 MiB)".to_owned());
                    }
                    let xml = std::fs::read_to_string(&path)
                        .map_err(|e| format!("Could not read {}: {e}", path.display()))?;
                    let profile_name = voicemeeter_profile_name_for_path(&path);
                    service
                        .import_voicemeeter_xml(&xml, &profile_name)
                        .map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update(cx, |view, cx| match result {
                Ok(summary) => {
                    let imported_snap = view.service.state_snapshot().to_snapshot();
                    if let Err(err) = save_workspace_snapshot(
                        &state_path,
                        MixerWorkspace::Voicemeeter,
                        &imported_snap,
                    ) {
                        warn!("could not save imported Voicemeeter workspace: {err}");
                    }
                    view.settings.voicemeeter_mode = true;
                    view.settings.voicemeeter_pro_mode = Some(true);
                    view.settings.pro_mode = true;
                    view.prefs.ui_mode = UiMode::Pro;
                    view.apps_modal_channel = None;
                    if view.settings.effective_mixer_layout() != MixerLayout::Vertical {
                        view.settings.set_mixer_layout(MixerLayout::Vertical);
                        view.page_nonce = view.page_nonce.wrapping_add(1);
                    }
                    view.save_user_settings();
                    flush_mixer_state(&view.service, &state_path);
                    view.sync_from_service(cx);
                    // Re-seed an open Setup Wizard so Steps 1-2 show the imported devices
                    // instead of re-applying the pre-import defaults on finish.
                    if let Some(prev) = view.onboarding.take() {
                        let mut wiz = OnboardingState::new(
                            &view.devices,
                            &view.state,
                            view.prefs.ui_mode,
                            &view.settings,
                        );
                        wiz.step = prev.step;
                        wiz.select_path(prev.path);
                        wiz.load_voicemeeter_potato = false;
                        wiz.auto_separate_apps = prev.auto_separate_apps;
                        view.onboarding = Some(wiz);
                    }
                    let mut msg = if summary.unmatched_devices.is_empty() {
                        format!(
                            "Imported {} strips & {} buses · {} devices matched (\"{}\")",
                            summary.strips_imported,
                            summary.buses_imported,
                            summary.matched_devices,
                            summary.profile_name,
                        )
                    } else {
                        format!(
                            "Imported {} strips & {} buses · {} matched, {} offline (\"{}\")",
                            summary.strips_imported,
                            summary.buses_imported,
                            summary.matched_devices,
                            summary.unmatched_devices.len(),
                            summary.profile_name,
                        )
                    };
                    if !summary.mic_dsp_imported.is_empty() {
                        msg += &format!(" · Mic DSP: {}", summary.mic_dsp_imported.join(", "));
                    }
                    if let Some(wired) = &summary.auto_wired_mic_output {
                        msg += &format!(" · Mic {wired}");
                    }
                    if !summary.patch_insert_strips.is_empty() {
                        msg += &format!(
                            " · Patch Insert on {}: re-add those VSTs via Import VST Chain…",
                            summary.patch_insert_strips.join(", ")
                        );
                    }
                    view.push_toast(msg, ToastKind::Success, cx);
                    view.refresh_endpoint_sessions(cx);
                    view.sync_sessions_poll_timer(cx);
                }
                Err(err) => {
                    view.push_toast(
                        format!("Voicemeeter import failed: {err}"),
                        ToastKind::Error,
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    /// Opens the native OS file picker and imports the chosen Voicemeeter Banana / Potato `.xml`.
    pub(crate) fn pick_and_import_voicemeeter_xml(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select Voicemeeter Banana / Potato XML".into()),
        });
        cx.spawn(async move |this, cx| match rx.await {
            Ok(Ok(Some(mut paths))) => {
                if let Some(path) = paths.pop() {
                    let _ = this.update(cx, |view, cx| view.import_voicemeeter_file(path, cx));
                }
            }
            Ok(Err(err)) => {
                let _ = this.update(cx, |view, cx| {
                    view.push_toast(
                        format!("Could not open file picker: {err}"),
                        ToastKind::Error,
                        cx,
                    );
                });
            }
            _ => {}
        })
        .detach();
    }

    /// The Mic strip, else the first channel (hotkey + import targets).
    pub(crate) fn mic_or_first_channel_id(&self) -> Option<ChannelId> {
        self.state
            .channels
            .iter()
            .find(|c| c.kind == ChannelKind::Mic)
            .or_else(|| self.state.channels.first())
            .map(|c| c.id)
    }

    /// Picks a Cantabile / Wave Link / Light Host / JSON plugin chain (max 2 MiB) and appends
    /// every plugin found in the scanned catalog onto `channel_id`, scanning first if needed.
    pub(crate) fn pick_and_import_vst_chain(
        &mut self,
        channel_id: ChannelId,
        cx: &mut Context<Self>,
    ) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select Cantabile / Wave Link / Light Host plugin chain".into()),
        });
        let service = self.service.clone();
        let catalog = self.plugin_catalog.clone().filter(|c| !c.is_empty());
        let scan_dirs = self.settings.vst_scan_paths.clone();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let path = match rx.await {
                Ok(Ok(Some(mut paths))) => match paths.pop() {
                    Some(path) => path,
                    None => return,
                },
                Ok(Err(err)) => {
                    let _ = this.update(cx, |view, cx| {
                        view.push_toast(
                            format!("Could not open file picker: {err}"),
                            ToastKind::Error,
                            cx,
                        );
                    });
                    return;
                }
                _ => return,
            };
            let result = bg
                .spawn(async move {
                    let read_err =
                        |e: std::io::Error| format!("Could not read {}: {e}", path.display());
                    if std::fs::metadata(&path).map_err(read_err)?.len()
                        > MAX_VST_CHAIN_BYTES as u64
                    {
                        return Err("Plugin chain file is too large (max 2 MiB)".to_owned());
                    }
                    let content = std::fs::read_to_string(&path).map_err(read_err)?;
                    let catalog = catalog.unwrap_or_else(|| {
                        service.set_plugin_scan_dirs(scan_dirs.clone());
                        let scanned = scan_plugins(&scan_dirs);
                        service.set_plugin_catalog(scanned.clone());
                        scanned
                    });
                    let file_name = path.file_name().and_then(|n| n.to_str());
                    service
                        .import_vst_chain(channel_id, &content, file_name, &catalog)
                        .map(|summary| (summary, catalog))
                        .map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update(cx, |view, cx| match result {
                Ok((summary, catalog)) => {
                    view.plugin_catalog = Some(catalog);
                    flush_mixer_state(&view.service, &default_state_path());
                    view.sync_from_service(cx);
                    let mut msg = format!(
                        "Imported {} plugin(s) from {} onto {}",
                        summary.matched_plugins.len(),
                        summary.source_host,
                        summary.channel_name
                    );
                    let missing = &summary.unmatched_plugins;
                    if !missing.is_empty() {
                        let shown: Vec<&str> = missing.iter().take(3).map(String::as_str).collect();
                        msg += &format!(
                            " · {} not found: {}{}",
                            missing.len(),
                            shown.join(", "),
                            if missing.len() > 3 { "…" } else { "" }
                        );
                    }
                    let kind = if summary.matched_plugins.is_empty() {
                        ToastKind::Info
                    } else {
                        ToastKind::Success
                    };
                    view.push_toast(msg, kind, cx);
                }
                Err(err) => view.push_toast(
                    format!("VST chain import failed: {err}"),
                    ToastKind::Error,
                    cx,
                ),
            });
        })
        .detach();
    }

    /// Prompts for a save location and exports full AudTato settings, live mixer state,
    /// Wave Link / Potato workspaces, soundboard pads, and saved profiles to JSON.
    pub(crate) fn pick_and_export_backup(&mut self, cx: &mut Context<Self>) {
        let dir = default_backup_export_dir();
        let rx = cx.prompt_for_new_path(&dir, Some("audtato-backup.json"));
        let service = self.service.clone();
        let settings = self.settings.clone();
        let state_path = default_state_path();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let mut path = match rx.await {
                Ok(Ok(Some(path))) => path,
                Ok(Err(err)) => {
                    let _ = this.update(cx, |view, cx| {
                        view.push_toast(
                            format!("Could not open save dialog: {err}"),
                            ToastKind::Error,
                            cx,
                        );
                    });
                    return;
                }
                _ => return,
            };
            if path.extension().is_none() {
                path.set_extension("json");
            }
            let result = bg
                .spawn(async move {
                    flush_mixer_state(&service, &state_path);
                    let backup = build_app_backup(&settings, &service, &state_path)
                        .map_err(|e| e.to_string())?;
                    write_backup_file(&path, &backup).map_err(|e| e.to_string())?;
                    Ok::<PathBuf, String>(path)
                })
                .await;
            let _ = this.update(cx, |view, cx| match result {
                Ok(saved_path) => view.push_toast(
                    format!("Backup exported to {}", saved_path.display()),
                    ToastKind::Success,
                    cx,
                ),
                Err(err) => {
                    view.push_toast(format!("Backup export failed: {err}"), ToastKind::Error, cx)
                }
            });
        })
        .detach();
    }

    /// Prompts for an AudTato backup `.json`, standalone `settings.json`, or `state.json` file.
    pub(crate) fn pick_and_import_backup(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select AudTato / AudLink Backup, settings.json, or state.json".into()),
        });
        cx.spawn(async move |this, cx| match rx.await {
            Ok(Ok(Some(mut paths))) => {
                if let Some(path) = paths.pop() {
                    let _ = this.update(cx, |view, cx| {
                        view.run_backup_import(BackupImportOrigin::File(path), cx);
                    });
                }
            }
            Ok(Err(err)) => {
                let _ = this.update(cx, |view, cx| {
                    view.push_toast(
                        format!("Could not open file picker: {err}"),
                        ToastKind::Error,
                        cx,
                    );
                });
            }
            _ => {}
        })
        .detach();
    }

    /// Prompts for an existing `AudLink`, `Audiorist`, or AudTato app data folder and imports it.
    pub(crate) fn pick_and_import_legacy_folder(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Select AudLink, Audiorist, or AudTato Data Folder".into()),
        });
        cx.spawn(async move |this, cx| match rx.await {
            Ok(Ok(Some(mut paths))) => {
                if let Some(path) = paths.pop() {
                    let label = folder_source_label(&path);
                    let _ = this.update(cx, |view, cx| {
                        view.run_backup_import(BackupImportOrigin::Folder(path, label), cx);
                    });
                }
            }
            Ok(Err(err)) => {
                let _ = this.update(cx, |view, cx| {
                    view.push_toast(
                        format!("Could not open folder picker: {err}"),
                        ToastKind::Error,
                        cx,
                    );
                });
            }
            _ => {}
        })
        .detach();
    }

    /// One-click migration from a detected legacy `AudLink` or `Audiorist` installation folder.
    pub(crate) fn import_legacy_installation(
        &mut self,
        install: LegacyAppInstallation,
        cx: &mut Context<Self>,
    ) {
        self.run_backup_import(
            BackupImportOrigin::Folder(install.data_dir, install.app_name),
            cx,
        );
    }

    fn run_backup_import(&mut self, origin: BackupImportOrigin, cx: &mut Context<Self>) {
        let service = self.service.clone();
        let state_path = default_state_path();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let result = bg
                .spawn(async move {
                    let (backup, kind) = match origin {
                        BackupImportOrigin::File(path) => {
                            read_backup_file(&path).map_err(|e| e.to_string())?
                        }
                        BackupImportOrigin::Folder(dir, source_app) => (
                            read_backup_from_data_dir(&dir, &source_app)
                                .map_err(|e| e.to_string())?,
                            ImportSourceKind::LegacyDirectory,
                        ),
                    };
                    let summary =
                        apply_backup_to_service(&backup, kind, &service, &mut |ws, snap| {
                            save_workspace_snapshot(&state_path, ws, snap)
                        })
                        .map_err(|e| e.to_string())?;
                    Ok::<(AppBackup, BackupImportSummary), String>((backup, summary))
                })
                .await;
            let _ = this.update(cx, |view, cx| match result {
                Ok((backup, summary)) => view.finish_ui_backup_import(backup, summary, cx),
                Err(err) => view.push_toast(format!("Import failed: {err}"), ToastKind::Error, cx),
            });
        })
        .detach();
    }

    fn finish_ui_backup_import(
        &mut self,
        backup: AppBackup,
        summary: BackupImportSummary,
        cx: &mut Context<Self>,
    ) {
        let had_state = summary.imported_mixer_state;
        if had_state {
            flush_mixer_state(&self.service, &default_state_path());
        }
        if let Some(settings) = backup.settings {
            self.apply_imported_user_settings_live(settings, cx);
        } else {
            if had_state {
                self.sync_layout_after_state_import();
            }
            self.sync_from_service(cx);
            if had_state {
                self.refresh_endpoint_sessions(cx);
                self.sync_sessions_poll_timer(cx);
            }
        }
        let toast_kind = if summary.warnings.is_empty() {
            ToastKind::Success
        } else {
            ToastKind::Info
        };
        self.push_toast(format_import_summary(&summary), toast_kind, cx);
        for warning in &summary.warnings {
            if summary.bypassed_plugins == 0 || !warning.contains("Bypassed ") {
                self.push_toast(warning.clone(), ToastKind::Info, cx);
            }
        }
    }

    fn sync_layout_after_state_import(&mut self) {
        let vm = self.service.state_snapshot().master.voicemeeter_mode;
        self.settings.voicemeeter_mode = vm;
        if vm {
            self.settings
                .set_mixer_layout(self.settings.last_console_layout());
        } else {
            self.settings.set_mixer_layout(MixerLayout::Matrix);
        }
        let pro = self.settings.effective_pro_mode(vm);
        self.settings.pro_mode = pro;
        self.prefs.ui_mode = if pro { UiMode::Pro } else { UiMode::Simple };
        self.apps_modal_channel = None;
        self.popover = None;
        self.focused_field = None;
        self.recording_hotkey = None;
        self.page_nonce = self.page_nonce.wrapping_add(1);
        self.save_user_settings();
    }

    /// Applies newly imported [`UserSettings`] live across theme, accent, layout, engine drafts,
    /// global hotkeys, Windows startup Run key, Eco mode, and persisted UI state.
    pub(crate) fn apply_imported_user_settings_live(
        &mut self,
        mut incoming: UserSettings,
        cx: &mut Context<Self>,
    ) {
        let live_vm = self.service.state_snapshot().master.voicemeeter_mode;
        incoming.voicemeeter_mode = live_vm;
        if live_vm {
            let layout = match incoming.effective_mixer_layout() {
                MixerLayout::Horizontal => MixerLayout::Horizontal,
                _ => incoming.last_console_layout(),
            };
            incoming.set_mixer_layout(layout);
        } else {
            incoming.set_mixer_layout(MixerLayout::Matrix);
        }
        incoming.pro_mode = incoming.effective_pro_mode(live_vm);
        incoming.mini_mode = self.mini_mode;

        let theme = incoming.effective_theme();
        if theme.is_dark() {
            self.last_dark_theme = Some(theme);
        }
        self.prefs.appearance = if theme.is_dark() {
            Appearance::Dark
        } else {
            Appearance::Light
        };
        self.prefs.ui_mode = if incoming.pro_mode {
            UiMode::Pro
        } else {
            UiMode::Simple
        };

        self.settings = incoming;
        self.close_to_tray_flag.set(self.settings.close_to_tray);
        self.eco_mode.set(self.settings.low_resource_mode);
        self.service
            .set_telemetry_power_mode(self.settings.low_resource_mode, self.ui_hidden.get());
        self.meter_store.update(cx, |store, cx| {
            store.set_eco_mode(self.settings.low_resource_mode);
            cx.notify();
        });

        let live_engine = self.service.state_snapshot().engine;
        let live_status = self.service.engine_status();
        self.draft_sample_rate = live_status.sample_rate;
        self.draft_buffer_frames = live_status.buffer_frames;
        self.draft_exclusive_mode = live_engine.exclusive_mode;
        self.draft_safe_buffer_mode = live_engine.safe_buffer_mode;

        self.sync_global_hotkeys();
        if let Err(err) = set_startup_enabled(
            self.settings.launch_at_startup,
            self.settings.start_minimized,
        ) {
            warn!("could not update Windows startup setting after import: {err}");
        }
        let _ = cleanup_legacy_startup_entries();

        if self.settings.onboarding_completed {
            self.onboarding = None;
        }
        self.support_banner_visible = self.onboarding.is_none()
            && self
                .settings
                .support_prompt
                .should_show(current_unix_secs());

        self.popover = None;
        self.apps_modal_channel = None;
        self.focused_field = None;
        self.recording_hotkey = None;
        self.page_nonce = self.page_nonce.wrapping_add(1);

        self.save_user_settings();
        self.sync_from_service(cx);
        self.refresh_endpoint_sessions(cx);
        self.sync_sessions_poll_timer(cx);
        self.sync_meter_store(cx);
    }

    fn refresh_devices_quiet(&mut self) {
        if let Ok(devices) = self.service.list_devices() {
            self.devices = devices;
        }
    }

    pub(crate) fn refresh_devices(&mut self, cx: &mut Context<Self>) {
        self.detected_voicemeeter_xmls = detect_voicemeeter_xml_paths();
        self.detected_legacy_installs = detect_legacy_installations();
        match self.service.list_devices() {
            Ok(devices) => {
                self.devices = devices;
                self.push_toast("Audio devices refreshed", ToastKind::Info, cx);
            }
            Err(err) => self.push_toast(err.to_string(), ToastKind::Error, cx),
        }
        self.refresh_endpoint_sessions(cx);
        cx.notify();
    }

    fn ensure_valid_selection(&mut self) {
        let valid = self
            .selected_channel
            .is_some_and(|id| self.state.channels.iter().any(|c| c.id == id && !c.hidden));
        if !valid {
            self.selected_channel = self.state.channels.iter().find(|c| !c.hidden).map(|c| c.id);
        }
        if self
            .effects_channel
            .is_some_and(|id| !self.state.channels.iter().any(|c| c.id == id))
        {
            self.effects_channel = self.selected_channel;
        }
        if let Some((id, _)) = self.fx_sheet {
            if !self.state.channels.iter().any(|c| c.id == id) {
                self.fx_sheet = None;
            }
        }
        if let Some(id) = self.apps_modal_channel {
            if !self.state.channels.iter().any(|c| c.id == id) {
                self.apps_modal_channel = None;
            }
        }
        self.record_source = self.effective_record_source();
        self.sync_selected_spectrum_channel();
        self.meter_cache.prune(&self.state);
    }

    /// Syncs current theme palette and active spectrum accents into `meter_store` and notifies
    /// leaf meter/capsule/spectrum views so slider drags, theme flips, and layout switches repaint
    /// in the same frame without touching `meter_store` inside `render()`.
    pub(crate) fn sync_meter_store(&self, cx: &mut Context<Self>) {
        self.sync_meter_visibility_flag();
        self.sync_telemetry_visibility();
        let p = self.palette();
        let master_accent = match self
            .state
            .master
            .effective_audition_target(&self.state.custom_mixes)
        {
            AuditionTarget::Stream => p.success,
            AuditionTarget::Custom { id } => self
                .state
                .custom_mixes
                .iter()
                .find(|m| m.id == id)
                .map(|m| parse_hex_color(&m.color_accent, p.accent))
                .unwrap_or(p.accent),
            AuditionTarget::Monitor | AuditionTarget::Both => p.accent,
        };
        let eq_accent = if self.active_page == NavPage::Effects {
            self.active_effects_channel()
        } else {
            self.selected_channel
                .and_then(|id| self.channel(id))
                .or_else(|| self.state.channels.first())
        }
        .map(|c| parse_hex_color(&c.color_accent, p.accent))
        .unwrap_or(p.accent);
        let eco = self.eco_mode.get();
        self.meter_store.update(cx, |store, cx| {
            store.set_eco_mode(eco);
            store.sync_visuals(p, master_accent, eq_accent);
            cx.notify();
        });
    }

    /// Applies a service result: refreshes the snapshot on success, raises an error toast otherwise.
    pub(crate) fn commit<T>(&mut self, res: crate::Result<T>, cx: &mut Context<Self>) -> Option<T> {
        let out = match res {
            Ok(val) => {
                self.state = self.service.state_snapshot();
                self.ensure_valid_selection();
                self.sync_meter_store(cx);
                Some(val)
            }
            Err(err) => {
                self.push_toast(err.to_string(), ToastKind::Error, cx);
                None
            }
        };
        cx.notify();
        out
    }

    pub(crate) fn channel(&self, id: ChannelId) -> Option<&ChannelState> {
        self.state.channels.iter().find(|c| c.id == id)
    }

    fn shows_meters(&self) -> bool {
        self.onboarding.is_none()
            && (self.mini_mode
                || matches!(
                    self.active_page,
                    NavPage::Mixer | NavPage::Recorder | NavPage::Effects
                ))
    }

    pub(crate) fn sync_meter_visibility_flag(&self) {
        self.ui_shows_meters.set(self.shows_meters());
    }

    fn sync_telemetry_visibility(&self) {
        if self.ui_hidden.get()
            && crate::ui::window_render_tier(self.window_hwnd.get())
                != crate::ui::WindowRenderTier::Hidden
        {
            self.ui_hidden.set(false);
            self.service
                .set_telemetry_power_mode(self.eco_mode.get(), false);
        }
    }

    /// Resolves `self.record_source`, falling back to `Stream` if a targeted custom mix was deleted.
    pub(crate) fn effective_record_source(&self) -> RecordingSource {
        match self.record_source {
            RecordingSource::Custom { id }
                if !self.state.custom_mixes.iter().any(|m| m.id == id) =>
            {
                RecordingSource::Stream
            }
            other => other,
        }
    }

    pub(crate) fn devices_in(&self, direction: AudioDirection) -> Vec<AudioDeviceInfo> {
        self.devices
            .iter()
            .filter(|d| d.direction == direction)
            .cloned()
            .collect()
    }

    pub(crate) fn hidden_count(&self) -> usize {
        self.state.channels.iter().filter(|c| c.hidden).count()
    }

    // --- Background discovery tasks (NEVER block UI thread or init MTA COM on UI thread) ---

    pub(crate) fn refresh_audio_apps(&mut self, cx: &mut Context<Self>) {
        if self.loading_apps {
            return;
        }
        self.loading_apps = true;
        self.apps_nonce = self.apps_nonce.wrapping_add(1);
        cx.notify();

        let service = self.service.clone();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let result = bg
                .spawn(async move {
                    clear_negative_process_cache();
                    let apps = service.list_audio_apps();
                    let titles = snapshot_window_titles();
                    if let Ok(ref list) = apps {
                        for app in list.iter().take(28) {
                            let _ = render_image_for_process(&app.process_name, Some(app.pid));
                        }
                    }
                    (apps, titles)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.loading_apps = false;
                view.window_titles = result.1;
                match result.0 {
                    Ok(apps) => view.audio_apps = apps,
                    Err(err) => view.push_toast(err.to_string(), ToastKind::Error, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn should_poll_endpoint_sessions(&self) -> bool {
        should_poll_potato_sessions(
            self.state.master.voicemeeter_mode,
            self.active_page,
            self.mini_mode,
            self.ui_hidden.get(),
            self.settings.effective_mixer_layout(),
        )
    }

    pub(crate) fn refresh_endpoint_sessions(&mut self, cx: &mut Context<Self>) {
        if self.sessions_refresh_in_flight {
            return;
        }
        self.sessions_refresh_in_flight = true;
        let epoch = self.sessions_mutation_epoch;

        let service = self.service.clone();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let res = bg
                .spawn(async move {
                    let sessions = service.list_endpoint_app_sessions();
                    if let Ok(ref list) = sessions {
                        for s in list {
                            let _ = render_image_for_process(&s.process_name, Some(s.pid));
                        }
                    }
                    sessions
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.sessions_refresh_in_flight = false;
                match res {
                    Ok(sessions) => {
                        if view.active_drag.is_none()
                            && view.sessions_mutation_epoch == epoch
                            && view.endpoint_sessions != sessions
                        {
                            view.endpoint_sessions = sessions;
                            cx.notify();
                        }
                    }
                    Err(err) => warn!("could not list endpoint app sessions: {err}"),
                }
            });
        })
        .detach();
    }

    fn sync_sessions_poll_timer(&mut self, cx: &mut Context<Self>) {
        if !self.should_poll_endpoint_sessions() {
            self._sessions_task = None;
            return;
        }
        if self._sessions_task.is_some() {
            return;
        }
        self._sessions_task = Some(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let keep_going = this
                .update(cx, |view, cx| {
                    if crate::ui::window_render_tier(view.window_hwnd.get())
                        == crate::ui::WindowRenderTier::Hidden
                    {
                        view.ui_hidden.set(true);
                    }
                    if !view.should_poll_endpoint_sessions() {
                        view._sessions_task = None;
                        return false;
                    }
                    view.refresh_endpoint_sessions(cx);
                    true
                })
                .unwrap_or(false);
            if !keep_going {
                break;
            }
        }));
    }

    pub(crate) fn set_app_session_volume(
        &mut self,
        endpoint_id: String,
        process_name: String,
        pid: Option<u32>,
        volume: f32,
        cx: &mut Context<Self>,
    ) {
        if !volume.is_finite() {
            return;
        }
        let vol = volume.clamp(0.0, 1.0);
        apply_optimistic_session_volume(
            &mut self.endpoint_sessions,
            &endpoint_id,
            &process_name,
            vol,
        );
        self.sessions_mutation_epoch = self.sessions_mutation_epoch.wrapping_add(1);
        cx.notify();

        let service = self.service.clone();
        cx.background_executor()
            .spawn(async move {
                if let Err(err) =
                    service.set_app_session_volume(&endpoint_id, &process_name, pid, vol)
                {
                    warn!("could not set app session volume: {err}");
                }
            })
            .detach();
    }

    pub(crate) fn toggle_app_session_mute(
        &mut self,
        endpoint_id: String,
        process_name: String,
        pid: Option<u32>,
        cx: &mut Context<Self>,
    ) {
        let Some(next_muted) = toggle_optimistic_session_mute(
            &mut self.endpoint_sessions,
            &endpoint_id,
            &process_name,
        ) else {
            return;
        };
        self.sessions_mutation_epoch = self.sessions_mutation_epoch.wrapping_add(1);
        cx.notify();

        let service = self.service.clone();
        cx.background_executor()
            .spawn(async move {
                if let Err(err) =
                    service.set_app_session_mute(&endpoint_id, &process_name, pid, next_muted)
                {
                    warn!("could not toggle app session mute: {err}");
                }
            })
            .detach();
    }

    pub(crate) fn scan_plugins_async(&mut self, cx: &mut Context<Self>) {
        if self.scanning_plugins {
            return;
        }
        self.scanning_plugins = true;
        self.scan_nonce = self.scan_nonce.wrapping_add(1);
        cx.notify();

        let extra_dirs = self.settings.vst_scan_paths.clone();
        let service = self.service.clone();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let found = bg
                .spawn(async move {
                    service.set_plugin_scan_dirs(extra_dirs.clone());
                    let catalog = scan_plugins(&extra_dirs);
                    service.set_plugin_catalog(catalog.clone());
                    catalog
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.scanning_plugins = false;
                let count = found.len();
                view.plugin_catalog = Some(found);
                view.push_toast(
                    format!("Plugin scan complete · {count} plugin(s) ready"),
                    ToastKind::Success,
                    cx,
                );
                cx.notify();
            });
        })
        .detach();
    }

    // --- Channel actions ---

    pub(crate) fn select_channel(&mut self, id: ChannelId, cx: &mut Context<Self>) {
        if self.selected_channel != Some(id) {
            self.selected_channel = Some(id);
            self.sync_selected_spectrum_channel();
            self.sync_meter_store(cx);
            cx.notify();
        }
    }

    pub(crate) fn add_channel(&mut self, kind: ChannelKind, cx: &mut Context<Self>) {
        let name = unique_name(
            channel_kind_label(kind),
            self.state.channels.iter().map(|c| c.name.as_str()),
        );
        self.add_channel_with_source(&name, kind, AudioSource::None, cx);
    }

    pub(crate) fn add_channel_from_app(&mut self, app: AudioAppInfo, cx: &mut Context<Self>) {
        let res = self.service.create_app_channel(app);
        if let Some(created) = self.commit(res, cx) {
            self.selected_channel = Some(created.id);
            let msg = match &created.source {
                AudioSource::Application {
                    isolated_device_name: Some(sink),
                    ..
                } => format!("Added {} · Isolated on {}", created.name, sink),
                _ => format!("Added {} · Process Loopback", created.name),
            };
            self.push_toast(msg, ToastKind::Success, cx);
        }
    }

    pub(crate) fn add_channel_with_source(
        &mut self,
        base_name: &str,
        kind: ChannelKind,
        source: AudioSource,
        cx: &mut Context<Self>,
    ) {
        let trimmed: String = base_name.trim().chars().take(42).collect();
        let base = if trimmed.is_empty() {
            channel_kind_label(kind)
        } else {
            &trimmed
        };
        let name = unique_name(base, self.state.channels.iter().map(|c| c.name.as_str()));
        let res = self.service.create_channel(ChannelConfig {
            name,
            kind,
            input_device_id: None,
            color_accent: None,
            source: Some(source),
        });
        if let Some(created) = self.commit(res, cx) {
            self.selected_channel = Some(created.id);
        }
    }

    pub(crate) fn start_channel_rename(
        &mut self,
        id: ChannelId,
        current_name: &str,
        cx: &mut Context<Self>,
    ) {
        self.rename_draft = current_name.to_owned();
        self.focused_field = Some(TextFieldId::ChannelRename(id));
        cx.notify();
    }

    pub(crate) fn commit_channel_rename(&mut self, id: ChannelId, cx: &mut Context<Self>) {
        let name = self.rename_draft.trim().to_owned();
        if name.is_empty() {
            self.push_toast("Channel name must not be empty", ToastKind::Error, cx);
            return;
        }
        let res = self.service.rename_channel(id, &name);
        if self.commit(res, cx).is_some() {
            self.focused_field = None;
            if matches!(self.popover, Some((PopoverKind::ChannelMenu(_), _))) {
                self.popover = None;
            }
            cx.notify();
        }
    }

    pub(crate) fn set_channel_source(
        &mut self,
        id: ChannelId,
        source: AudioSource,
        cx: &mut Context<Self>,
    ) {
        let res = self.service.set_channel_source(id, source);
        self.commit(res, cx);
    }

    pub(crate) fn delete_channel(&mut self, id: ChannelId, cx: &mut Context<Self>) {
        let name = self.channel(id).map(|c| c.name.clone()).unwrap_or_default();
        let res = self.service.delete_channel(id);
        if self.commit(res, cx).is_some() {
            self.push_toast(format!("Removed {name}"), ToastKind::Info, cx);
        }
    }

    pub(crate) fn set_channel_hidden(
        &mut self,
        id: ChannelId,
        hidden: bool,
        cx: &mut Context<Self>,
    ) {
        let res = self.service.set_channel_hidden(id, hidden);
        self.commit(res, cx);
    }

    pub(crate) fn show_all_hidden(&mut self, cx: &mut Context<Self>) {
        let hidden: Vec<ChannelId> = self
            .state
            .channels
            .iter()
            .filter(|c| c.hidden)
            .map(|c| c.id)
            .collect();
        for id in hidden {
            let res = self.service.set_channel_hidden(id, false);
            if self.commit(res, cx).is_none() {
                break;
            }
        }
    }

    pub(crate) fn set_channel_input(
        &mut self,
        id: ChannelId,
        device: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let res = self.service.update_channel(
            id,
            ChannelPatch {
                input_device_id: Some(device.unwrap_or_default()),
                ..Default::default()
            },
        );
        self.commit(res, cx);
    }

    pub(crate) fn set_channel_gain(
        &mut self,
        id: ChannelId,
        bus: OutputBus,
        gain_db: f32,
        cx: &mut Context<Self>,
    ) {
        let next = gain_db.clamp(MIN_GAIN_DB, MAX_GAIN_DB);
        let current = self.channel(id).map(|c| match bus {
            OutputBus::Monitor => c.monitor_gain_db,
            OutputBus::Stream => c.stream_gain_db,
        });
        if current.is_some_and(|cur| (cur - next).abs() < 0.05) {
            return;
        }
        let res = self.service.set_channel_gain(id, bus, next);
        self.commit(res, cx);
    }

    pub(crate) fn adjust_channel_gain(
        &mut self,
        id: ChannelId,
        bus: OutputBus,
        delta_db: f32,
        cx: &mut Context<Self>,
    ) {
        let Some(ch) = self.channel(id) else {
            return;
        };
        let current = match bus {
            OutputBus::Monitor => ch.monitor_gain_db,
            OutputBus::Stream => ch.stream_gain_db,
        };
        let next = ((current.max(-60.0) + delta_db) * 10.0).round() / 10.0;
        self.set_channel_gain(id, bus, next, cx);
    }

    pub(crate) fn reset_channel_volumes(&mut self, id: ChannelId, cx: &mut Context<Self>) {
        let res = self.service.reset_channel_routed_volumes(id);
        self.commit(res, cx);
    }

    /// Unified mix-column routing setter (Monitor, Stream, or Custom Mix): clears stale mute flags.
    pub(crate) fn set_channel_mix_routed(
        &mut self,
        id: ChannelId,
        col: MixColumnId,
        routed: bool,
        cx: &mut Context<Self>,
    ) {
        self.select_channel(id, cx);
        let res = self.service.set_channel_mix_routed(id, col, routed);
        self.commit(res, cx);
    }

    pub(crate) fn toggle_channel_mix_route(
        &mut self,
        id: ChannelId,
        col: MixColumnId,
        cx: &mut Context<Self>,
    ) {
        let routed = self.channel(id).is_some_and(|c| c.is_routed_to_mix(col));
        self.set_channel_mix_routed(id, col, !routed, cx);
    }

    /// Unified mix-column mute toggle (Monitor, Stream, or Custom Mix; only mutates routed mixes).
    pub(crate) fn toggle_channel_mix_mute(
        &mut self,
        id: ChannelId,
        col: MixColumnId,
        cx: &mut Context<Self>,
    ) {
        self.select_channel(id, cx);
        let res = self.service.toggle_channel_mix_mute(id, col);
        self.commit(res, cx);
    }

    /// Unified mix-column gain setter honoring `linked_faders` across all routed mixes.
    pub(crate) fn set_channel_mix_gain(
        &mut self,
        id: ChannelId,
        col: MixColumnId,
        gain_db: f32,
        cx: &mut Context<Self>,
    ) {
        let next = gain_db.clamp(MIN_GAIN_DB, MAX_GAIN_DB);
        if self
            .channel(id)
            .is_some_and(|c| (c.mix_gain_db(col) - next).abs() < 0.05)
        {
            return;
        }
        let res = self.service.set_channel_mix_gain(id, col, next);
        self.commit(res, cx);
    }

    pub(crate) fn channel_mix_slider_input(
        &mut self,
        id: ChannelId,
        col: MixColumnId,
        input: SliderInput,
        cx: &mut Context<Self>,
    ) {
        self.select_channel(id, cx);
        let current = self.channel(id).map_or(0.0, |c| c.mix_gain_db(col));
        let next = match input {
            SliderInput::Set(r) => ratio_to_gain_db(r),
            SliderInput::Step(d) => ((current.max(-60.0) + d) * 10.0).round() / 10.0,
            SliderInput::Reset => 0.0,
        };
        self.set_channel_mix_gain(id, col, next, cx);
    }

    /// Ganged channel master fader: shifts all routed mixes of `id` together preserving offsets.
    pub(crate) fn set_channel_master_gain(
        &mut self,
        id: ChannelId,
        target_db: f32,
        cx: &mut Context<Self>,
    ) {
        let next = target_db.clamp(MIN_GAIN_DB, MAX_GAIN_DB);
        let visible = self.state.ordered_visible_mix_columns();
        if self
            .channel(id)
            .is_some_and(|c| (c.master_fader_gain_db(&visible) - next).abs() < 0.05)
        {
            return;
        }
        let res = self.service.set_channel_master_gain(id, next);
        self.commit(res, cx);
    }

    pub(crate) fn channel_master_slider_input(
        &mut self,
        id: ChannelId,
        input: SliderInput,
        cx: &mut Context<Self>,
    ) {
        self.select_channel(id, cx);
        let visible = self.state.ordered_visible_mix_columns();
        let current = self
            .channel(id)
            .map_or(0.0, |c| c.master_fader_gain_db(&visible));
        let next = match input {
            SliderInput::Set(r) => ratio_to_gain_db(r),
            SliderInput::Step(d) => ((current.max(-60.0) + d) * 10.0).round() / 10.0,
            SliderInput::Reset => 0.0,
        };
        self.set_channel_master_gain(id, next, cx);
    }

    /// Unified master mute: silences or restores ALL currently routed mixes of `id`
    /// (Monitor, Stream, AND Custom Mixes like `MicFX`) and clears stale unrouted mute flags.
    pub(crate) fn toggle_channel_mute_all(&mut self, id: ChannelId, cx: &mut Context<Self>) {
        self.select_channel(id, cx);
        let res = self.service.toggle_channel_mute_all_routed(id);
        self.commit(res, cx);
    }

    /// Unified master-level slider handler for any mix column (Monitor, Stream, or Custom Mix).
    pub(crate) fn mix_header_slider_input(
        &mut self,
        col: MixColumnId,
        input: SliderInput,
        cx: &mut Context<Self>,
    ) {
        match col {
            MixColumnId::Monitor => self.bus_slider_input(BananaBus::A1, input, cx),
            MixColumnId::Stream => self.bus_slider_input(BananaBus::B1, input, cx),
            MixColumnId::Custom { id } => self.custom_mix_slider_input(id, input, cx),
        }
    }

    /// Unified master mute toggle for any mix column (Monitor, Stream, or Custom Mix).
    pub(crate) fn toggle_mix_header_mute(&mut self, col: MixColumnId, cx: &mut Context<Self>) {
        match col {
            MixColumnId::Monitor => self.toggle_bus_mute(BananaBus::A1, cx),
            MixColumnId::Stream => self.toggle_bus_mute(BananaBus::B1, cx),
            MixColumnId::Custom { id } => self.toggle_custom_mix_mute(id, cx),
        }
    }

    /// Switches active audition ("Listening to") to `col`.
    pub(crate) fn audition_mix_column(&mut self, col: MixColumnId, cx: &mut Context<Self>) {
        let target = match col {
            MixColumnId::Monitor => AuditionTarget::Monitor,
            MixColumnId::Stream => AuditionTarget::Stream,
            MixColumnId::Custom { id } => AuditionTarget::Custom { id },
        };
        self.set_audition_target(target, cx);
    }

    pub(crate) fn toggle_channel_link(&mut self, id: ChannelId, cx: &mut Context<Self>) {
        let res = self.service.toggle_channel_link(id);
        self.commit(res, cx);
    }

    pub(crate) fn toggle_channel_solo(&mut self, id: ChannelId, cx: &mut Context<Self>) {
        let res = self.service.toggle_channel_solo(id);
        self.commit(res, cx);
    }

    pub(crate) fn toggle_channel_mono(&mut self, id: ChannelId, cx: &mut Context<Self>) {
        let res = self.service.toggle_channel_mono(id);
        self.commit(res, cx);
    }

    pub(crate) fn set_channel_input_mode(
        &mut self,
        id: ChannelId,
        mode: InputChannelMode,
        cx: &mut Context<Self>,
    ) {
        let res = self.service.set_channel_input_mode(id, mode);
        self.commit(res, cx);
    }

    pub(crate) fn toggle_channel_phase(&mut self, id: ChannelId, cx: &mut Context<Self>) {
        let next = self
            .state
            .channels
            .iter()
            .find(|c| c.id == id)
            .map(|c| !c.phase_invert)
            .unwrap_or(false);
        let res = self.service.update_channel(
            id,
            ChannelPatch {
                phase_invert: Some(next),
                ..ChannelPatch::default()
            },
        );
        self.commit(res, cx);
    }

    pub(crate) fn set_channel_input_trim(
        &mut self,
        id: ChannelId,
        trim_db: f32,
        cx: &mut Context<Self>,
    ) {
        let clamped = trim_db.clamp(MIN_INPUT_TRIM_DB, MAX_INPUT_TRIM_DB);
        let res = self.service.update_channel(
            id,
            ChannelPatch {
                input_gain_db: Some(clamped),
                ..ChannelPatch::default()
            },
        );
        self.commit(res, cx);
    }

    pub(crate) fn set_channel_pan(&mut self, id: ChannelId, pan: f32, cx: &mut Context<Self>) {
        let clamped = pan.clamp(-1.0, 1.0);
        let res = self.service.update_channel(
            id,
            ChannelPatch {
                pan: Some(clamped),
                ..ChannelPatch::default()
            },
        );
        self.commit(res, cx);
    }

    pub(crate) fn toggle_channel_bus(
        &mut self,
        id: ChannelId,
        bus: BananaBus,
        cx: &mut Context<Self>,
    ) {
        let res = self.service.toggle_channel_banana_bus(id, bus);
        self.commit(res, cx);
    }

    // --- Sound FX & Plugin actions ---

    pub(crate) fn mutate_channel_dsp(
        &mut self,
        id: ChannelId,
        mutate: impl FnOnce(&mut DspChainConfig),
        cx: &mut Context<Self>,
    ) {
        let Some(mut dsp) = self.channel(id).map(|c| c.dsp_chain) else {
            return;
        };
        let before = dsp;
        mutate(&mut dsp);
        if dsp != before {
            let res = self.service.update_channel_dsp(id, dsp);
            self.commit(res, cx);
        }
    }

    pub(crate) fn toggle_fx_bypass(&mut self, id: ChannelId, cx: &mut Context<Self>) {
        self.mutate_channel_dsp(id, |d| d.dsp_bypass = !d.dsp_bypass, cx);
    }

    pub(crate) fn set_builtin_effect_enabled(
        &mut self,
        id: ChannelId,
        kind: BuiltinEffectKind,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        if kind == BuiltinEffectKind::ToneAndPan {
            if let Some(mut pan) = self.channel(id).map(|c| c.intellipan) {
                pan.enabled = enabled;
                self.set_intellipan(id, pan, cx);
                if enabled && self.channel(id).is_some_and(|c| c.dsp_chain.dsp_bypass) {
                    self.mutate_channel_dsp(id, |d| d.dsp_bypass = false, cx);
                }
            }
            return;
        }
        self.mutate_channel_dsp(
            id,
            |d| {
                match kind {
                    BuiltinEffectKind::AntiFeedback => d.anti_feedback.enabled = enabled,
                    BuiltinEffectKind::RnNoise => d.noise_suppression.enabled = enabled,
                    BuiltinEffectKind::Eq => {
                        d.eq.enabled = enabled;
                        if !enabled {
                            d.eq.high_pass.enabled = false;
                        }
                    }
                    BuiltinEffectKind::DeEsser => d.de_esser.enabled = enabled,
                    BuiltinEffectKind::NoiseGate => d.noise_gate.enabled = enabled,
                    BuiltinEffectKind::Compressor => d.compressor.enabled = enabled,
                    BuiltinEffectKind::Limiter => d.limiter.enabled = enabled,
                    BuiltinEffectKind::Spatial3D => {
                        d.spatial.mode = if enabled {
                            SpatialMode::Spatial3D
                        } else {
                            SpatialMode::Off
                        };
                    }
                    BuiltinEffectKind::ToneAndPan => {}
                }
                if enabled {
                    d.dsp_bypass = false;
                }
            },
            cx,
        );
    }

    pub(crate) fn apply_voice_preset(
        &mut self,
        id: ChannelId,
        preset: VoicePreset,
        cx: &mut Context<Self>,
    ) {
        let res = self.service.apply_channel_voice_preset(id, preset);
        self.commit(res, cx);
    }

    pub(crate) fn set_simple_macros(
        &mut self,
        id: ChannelId,
        comp: f32,
        gate: f32,
        cx: &mut Context<Self>,
    ) {
        let (comp, gate) = (comp.clamp(0.0, 1.0), gate.clamp(0.0, 1.0));
        let Some(fx) = self.channel(id).map(|c| c.simple_fx) else {
            return;
        };
        if (fx.comp_amount - comp).abs() < 0.005 && (fx.gate_amount - gate).abs() < 0.005 {
            return;
        }
        let res = self.service.set_channel_simple_macros(id, comp, gate);
        self.commit(res, cx);
    }

    pub(crate) fn set_intellipan(
        &mut self,
        id: ChannelId,
        mut config: IntellipanConfig,
        cx: &mut Context<Self>,
    ) {
        config.color_x = config.color_x.clamp(-1.0, 1.0);
        config.color_y = config.color_y.clamp(-1.0, 1.0);
        config.pan_x = config.pan_x.clamp(-1.0, 1.0);
        config.pan_y = config.pan_y.clamp(-1.0, 1.0);
        config.sync_active_xy();
        if self.channel(id).is_some_and(|c| c.intellipan == config) {
            return;
        }
        let res = self.service.set_channel_intellipan(id, config);
        self.commit(res, cx);
    }

    pub(crate) fn set_channel_spatial(
        &mut self,
        id: ChannelId,
        config: SpatialConfig,
        cx: &mut Context<Self>,
    ) {
        if self
            .channel(id)
            .is_some_and(|c| c.dsp_chain.spatial == config)
        {
            return;
        }
        let res = self.service.set_channel_spatial(id, config);
        self.commit(res, cx);
    }

    pub(crate) fn apply_channel_spatial_preset(
        &mut self,
        id: ChannelId,
        preset: SpatialPreset,
        cx: &mut Context<Self>,
    ) {
        let res = self.service.apply_channel_spatial_preset(id, preset);
        self.commit(res, cx);
    }

    pub(crate) fn add_channel_plugin(
        &mut self,
        id: ChannelId,
        plugin: PluginDescriptor,
        cx: &mut Context<Self>,
    ) {
        let name = plugin.name.clone();
        let service = self.service.clone();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let res = bg
                .spawn(async move { service.add_channel_plugin(id, plugin) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.sync_from_service(cx);
                match res {
                    Ok(_) => view.push_toast(format!("Loaded {name}"), ToastKind::Success, cx),
                    Err(err) => view.push_toast(err.to_string(), ToastKind::Error, cx),
                }
            });
        })
        .detach();
    }

    pub(crate) fn toggle_channel_plugin(
        &mut self,
        ch_id: ChannelId,
        slot_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        let service = self.service.clone();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let res = bg
                .spawn(async move { service.toggle_channel_plugin(ch_id, slot_id) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.sync_from_service(cx);
                if let Err(err) = res {
                    view.push_toast(err.to_string(), ToastKind::Error, cx);
                }
            });
        })
        .detach();
    }

    pub(crate) fn remove_channel_plugin(
        &mut self,
        ch_id: ChannelId,
        slot_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        let service = self.service.clone();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let res = bg
                .spawn(async move { service.remove_channel_plugin(ch_id, slot_id) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.sync_from_service(cx);
                if let Err(err) = res {
                    view.push_toast(err.to_string(), ToastKind::Error, cx);
                }
            });
        })
        .detach();
    }

    pub(crate) fn reorder_channel_plugin_to(
        &mut self,
        ch_id: ChannelId,
        dragged: Uuid,
        target: Uuid,
        cx: &mut Context<Self>,
    ) {
        let Some(ch) = self.channel(ch_id) else {
            return;
        };
        let mut ids: Vec<Uuid> = ch.plugins.iter().map(|p| p.slot_id).collect();
        if reorder_slice_item(&mut ids, &dragged, &target) {
            let service = self.service.clone();
            let bg = cx.background_executor().clone();
            cx.spawn(async move |this, cx| {
                let res = bg
                    .spawn(async move { service.reorder_channel_plugins(ch_id, &ids) })
                    .await;
                let _ = this.update(cx, |view, cx| {
                    view.sync_from_service(cx);
                    if let Err(err) = res {
                        view.push_toast(err.to_string(), ToastKind::Error, cx);
                    }
                });
            })
            .detach();
        }
    }

    pub(crate) fn open_plugin_editor(
        &mut self,
        ch_id: ChannelId,
        slot_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        let service = self.service.clone();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let res = bg
                .spawn(async move { service.open_plugin_editor(ch_id, slot_id) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.sync_from_service(cx);
                if let Err(err) = res {
                    view.push_toast(err.to_string(), ToastKind::Error, cx);
                }
            });
        })
        .detach();
    }

    // --- Soundboard actions ---

    pub(crate) fn trigger_sound_pad(&mut self, id: &str, cx: &mut Context<Self>) {
        match self.service.trigger_sound_pad(id) {
            Ok(()) => {
                self.flashing_pad_id = Some(id.to_owned());
                self.pad_flash_nonce = self.pad_flash_nonce.wrapping_add(1);
                cx.notify();
            }
            Err(err) => self.push_toast(err.to_string(), ToastKind::Error, cx),
        }
    }

    pub(crate) fn stop_soundboard(&mut self, cx: &mut Context<Self>) {
        self.service.stop_soundboard();
        self.previewing_recording = None;
        self.flashing_pad_id = None;
        cx.notify();
    }

    pub(crate) fn toggle_sound_pad_route(
        &mut self,
        id: &str,
        monitor: bool,
        cx: &mut Context<Self>,
    ) {
        let mut pads = self.sound_pads.clone();
        if let Some(pad) = pads.iter_mut().find(|p| p.id == id) {
            if monitor {
                pad.route_to_monitor = !pad.route_to_monitor;
            } else {
                pad.route_to_stream = !pad.route_to_stream;
            }
            self.persist_sound_pads(pads, cx);
        }
    }

    pub(crate) fn toggle_sound_pad_custom_mix(
        &mut self,
        id: &str,
        mix_id: MixId,
        cx: &mut Context<Self>,
    ) {
        let mut pads = self.sound_pads.clone();
        if let Some(pad) = pads.iter_mut().find(|p| p.id == id) {
            if let Some(pos) = pad.custom_mix_ids.iter().position(|&m| m == mix_id) {
                pad.custom_mix_ids.remove(pos);
            } else {
                pad.custom_mix_ids.push(mix_id);
            }
            self.persist_sound_pads(pads, cx);
        }
    }

    pub(crate) fn set_sound_pad_volume(&mut self, id: &str, db: f32, cx: &mut Context<Self>) {
        let mut pads = self.sound_pads.clone();
        if let Some(pad) = pads.iter_mut().find(|p| p.id == id) {
            if (pad.volume_db - db).abs() < 0.05 {
                return;
            }
            pad.volume_db = db;
            self.persist_sound_pads(pads, cx);
        }
    }

    pub(crate) fn delete_sound_pad(&mut self, id: &str, cx: &mut Context<Self>) {
        let mut pads = self.sound_pads.clone();
        pads.retain(|p| p.id != id);
        self.persist_sound_pads(pads, cx);
    }

    pub(crate) fn restore_starter_pads(&mut self, cx: &mut Context<Self>) {
        self.persist_sound_pads(SoundPad::builtin_pads(), cx);
    }

    pub(crate) fn add_wav_pad_from_draft(&mut self, cx: &mut Context<Self>) {
        let clean_path = self.pad_path_draft.trim().trim_matches('"').to_owned();
        if clean_path.is_empty() {
            self.push_toast("Enter a path to a .wav file", ToastKind::Error, cx);
            return;
        }
        let fallback_name = Path::new(&clean_path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Sound Pad")
            .to_owned();
        let name = if self.pad_name_draft.trim().is_empty() {
            fallback_name
        } else {
            self.pad_name_draft.trim().to_owned()
        };
        let mut pads = self.sound_pads.clone();
        pads.push(SoundPad {
            id: format!("wav-{}", Uuid::new_v4()),
            name: name.clone(),
            file_path: Some(clean_path),
            builtin_synth: None,
            color_accent: self.pad_color_draft.clone(),
            ..SoundPad::default()
        });
        if self.persist_sound_pads(pads, cx) {
            self.pad_name_draft.clear();
            self.pad_path_draft.clear();
            self.pad_form_open = false;
            self.blur_text_field(cx);
            self.push_toast(format!("Added pad {name}"), ToastKind::Success, cx);
        }
    }

    fn persist_sound_pads(&mut self, pads: Vec<SoundPad>, cx: &mut Context<Self>) -> bool {
        match self.service.set_sound_pads(pads.clone()) {
            Ok(()) => {
                self.sound_pads = pads;
                cx.notify();
                true
            }
            Err(err) => {
                self.push_toast(err.to_string(), ToastKind::Error, cx);
                false
            }
        }
    }

    // --- Custom Mixes & Routing actions ---

    pub(crate) fn create_mix_from_draft(&mut self, cx: &mut Context<Self>) {
        let base = self.new_mix_name_draft.trim();
        let name = if base.is_empty() {
            unique_name(
                "Custom Mix",
                self.state.custom_mixes.iter().map(|m| m.name.as_str()),
            )
        } else {
            base.to_owned()
        };
        let res = self.service.create_mix(&name, self.new_mix_kind, None);
        if self.commit(res, cx).is_some() {
            self.new_mix_name_draft.clear();
            self.blur_text_field(cx);
            if matches!(self.popover, Some((PopoverKind::AddMix, _))) {
                self.popover = None;
            }
            self.push_toast(format!("Created mix {name}"), ToastKind::Success, cx);
        }
    }

    pub(crate) fn rename_builtin_mix(
        &mut self,
        bus: OutputBus,
        name: String,
        cx: &mut Context<Self>,
    ) -> bool {
        let res = self.service.rename_builtin_mix(bus, name);
        self.commit(res, cx).is_some()
    }

    pub(crate) fn set_builtin_mix_visible(
        &mut self,
        bus: OutputBus,
        visible: bool,
        cx: &mut Context<Self>,
    ) {
        let label = match bus {
            OutputBus::Monitor => self.state.master.monitor_display_name().to_owned(),
            OutputBus::Stream => self.state.master.stream_display_name().to_owned(),
        };
        let res = self.service.set_builtin_mix_visible(bus, visible);
        if self.commit(res, cx).is_some() {
            let msg = if visible {
                format!("Restored {label}")
            } else {
                format!("Removed {label}")
            };
            self.push_toast(msg, ToastKind::Info, cx);
        }
    }

    pub(crate) fn commit_mix_popover_rename(
        &mut self,
        target: MatrixMixTarget,
        cx: &mut Context<Self>,
    ) {
        let name = self.rename_draft.trim().to_owned();
        if name.is_empty() {
            self.push_toast("Mix name must not be empty", ToastKind::Error, cx);
            return;
        }
        let ok = match target {
            MatrixMixTarget::Monitor => self.rename_builtin_mix(OutputBus::Monitor, name, cx),
            MatrixMixTarget::Stream => self.rename_builtin_mix(OutputBus::Stream, name, cx),
            MatrixMixTarget::Custom(id) => {
                let res = self.service.update_mix(
                    id,
                    CustomMixPatch {
                        name: Some(name),
                        ..Default::default()
                    },
                );
                self.commit(res, cx).is_some()
            }
        };
        if ok {
            self.focused_field = None;
            if matches!(self.popover, Some((PopoverKind::MixMenu(_), _))) {
                self.popover = None;
            }
            cx.notify();
        }
    }

    pub(crate) fn start_mix_rename(
        &mut self,
        id: MixId,
        current_name: &str,
        cx: &mut Context<Self>,
    ) {
        self.rename_draft = current_name.to_owned();
        self.focused_field = Some(TextFieldId::MixRename(id));
        cx.notify();
    }

    pub(crate) fn set_custom_mix_gain(&mut self, id: MixId, gain_db: f32, cx: &mut Context<Self>) {
        let next = gain_db.clamp(MIN_GAIN_DB, MAX_GAIN_DB);
        if self
            .state
            .custom_mixes
            .iter()
            .find(|m| m.id == id)
            .is_some_and(|m| (m.gain_db - next).abs() < 0.05)
        {
            return;
        }
        let res = self.service.update_mix(
            id,
            CustomMixPatch {
                gain_db: Some(next),
                ..Default::default()
            },
        );
        self.commit(res, cx);
    }

    pub(crate) fn custom_mix_slider_input(
        &mut self,
        id: MixId,
        input: SliderInput,
        cx: &mut Context<Self>,
    ) {
        let current = self
            .state
            .custom_mixes
            .iter()
            .find(|m| m.id == id)
            .map_or(0.0, |m| m.gain_db);
        let next = match input {
            SliderInput::Set(r) => ratio_to_gain_db(r),
            SliderInput::Step(d) => ((current.max(-60.0) + d) * 10.0).round() / 10.0,
            SliderInput::Reset => 0.0,
        };
        self.set_custom_mix_gain(id, next, cx);
    }

    pub(crate) fn toggle_custom_mix_mute(&mut self, id: MixId, cx: &mut Context<Self>) {
        let Some(muted) = self
            .state
            .custom_mixes
            .iter()
            .find(|m| m.id == id)
            .map(|m| m.muted)
        else {
            return;
        };
        let res = self.service.update_mix(
            id,
            CustomMixPatch {
                muted: Some(!muted),
                ..Default::default()
            },
        );
        self.commit(res, cx);
    }

    pub(crate) fn set_custom_mix_device(
        &mut self,
        id: MixId,
        device: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let res = self.service.update_mix(
            id,
            CustomMixPatch {
                output_device_id: Some(device.unwrap_or_default()),
                ..Default::default()
            },
        );
        self.commit(res, cx);
    }

    pub(crate) fn delete_custom_mix(&mut self, id: MixId, cx: &mut Context<Self>) {
        let res = self.service.delete_mix(id);
        if self.commit(res, cx).is_some() {
            self.push_toast("Custom mix removed", ToastKind::Info, cx);
        }
    }

    pub(crate) fn reorder_mix_column_to(
        &mut self,
        dragged: MixColumnId,
        target: MixColumnId,
        cx: &mut Context<Self>,
    ) {
        let mut cols = self.state.ordered_visible_mix_columns();
        if reorder_slice_item(&mut cols, &dragged, &target) {
            let res = self.service.reorder_mixes(cols);
            self.commit(res, cx);
        }
    }

    pub(crate) fn reorder_channel_to(
        &mut self,
        dragged: ChannelId,
        target: ChannelId,
        cx: &mut Context<Self>,
    ) {
        let mut ids: Vec<ChannelId> = self.state.channels.iter().map(|c| c.id).collect();
        if reorder_slice_item(&mut ids, &dragged, &target) {
            let res = self.service.reorder_channels(ids);
            self.commit(res, cx);
        }
    }

    pub(crate) fn toggle_channel_custom_mix(
        &mut self,
        ch_id: ChannelId,
        mix_id: MixId,
        routed: bool,
        cx: &mut Context<Self>,
    ) {
        self.set_channel_mix_routed(ch_id, MixColumnId::Custom { id: mix_id }, routed, cx);
    }

    pub(crate) fn open_driver_folder(&mut self, cx: &mut Context<Self>) {
        let candidates = [
            PathBuf::from("drivers").join("audtato-vad"),
            std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|d| d.join("drivers").join("audtato-vad")))
                .unwrap_or_else(|| PathBuf::from("drivers")),
        ];
        let dir = candidates
            .into_iter()
            .find(|p| p.is_dir())
            .unwrap_or_else(|| PathBuf::from("drivers/audtato-vad"));
        open_path_in_shell(&dir, "driver folder", self, cx);
    }

    pub(crate) fn route_stream_to_virtual_sink(
        &mut self,
        device_id: String,
        device_name: String,
        capture_hint: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let res = self
            .service
            .switch_output_device(OutputBus::Stream, Some(device_id));
        if self.commit(res, cx).is_some() {
            let msg = match capture_hint {
                Some(hint) => format!(
                    "Stream Mix routed to {device_name} — select \"{hint}\" as Input Device in Discord or OBS."
                ),
                None => format!("Stream Mix routed to {device_name}."),
            };
            self.push_toast(msg, ToastKind::Success, cx);
        }
    }

    pub(crate) fn open_vb_cable_page(&mut self, cx: &mut Context<Self>) {
        const URL: &str = "https://vb-audio.com/Cable/";
        #[cfg(windows)]
        let res = {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            Command::new("cmd")
                .args(["/C", "start", "", URL])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
        };
        #[cfg(target_os = "macos")]
        let res = Command::new("open").arg(URL).spawn();
        #[cfg(all(not(windows), not(target_os = "macos")))]
        let res = Command::new("xdg-open").arg(URL).spawn();

        match res {
            Ok(_) => self.push_toast(
                "Opened vb-audio.com/Cable/ — install VB-Cable, then click Refresh Devices.",
                ToastKind::Info,
                cx,
            ),
            Err(err) => self.push_toast(
                format!("Couldn't open VB-Cable download page: {err}"),
                ToastKind::Error,
                cx,
            ),
        }
    }

    fn open_support_url(&mut self, url: &str, platform: &str, cx: &mut Context<Self>) {
        cx.open_url(url);
        self.settings
            .support_prompt
            .apply_action(SupportPromptAction::Supported, current_unix_secs());
        self.support_banner_visible = false;
        self.popover = None;
        self.save_user_settings();
        self.push_toast(
            format!("Opened {platform} in your browser. Thank you for supporting AudTato!"),
            ToastKind::Info,
            cx,
        );
    }

    pub(crate) fn open_github_sponsors(&mut self, cx: &mut Context<Self>) {
        self.open_support_url(GITHUB_SPONSORS_URL, "GitHub Sponsors", cx);
    }

    pub(crate) fn open_kofi(&mut self, cx: &mut Context<Self>) {
        self.open_support_url(KOFI_URL, "Ko-fi", cx);
    }

    pub(crate) fn dismiss_support_banner(
        &mut self,
        action: SupportPromptAction,
        cx: &mut Context<Self>,
    ) {
        self.settings
            .support_prompt
            .apply_action(action, current_unix_secs());
        self.support_banner_visible = false;
        self.save_user_settings();
        cx.notify();
    }

    pub(crate) fn set_support_reminders_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if enabled {
            self.settings.support_prompt.dismissed_forever = false;
            self.settings.support_prompt.snoozed_until_unix_secs = 0;
        } else {
            self.settings
                .support_prompt
                .apply_action(SupportPromptAction::Never, current_unix_secs());
            self.support_banner_visible = false;
        }
        self.save_user_settings();
        cx.notify();
    }

    pub(crate) fn open_support_settings(&mut self, cx: &mut Context<Self>) {
        self.popover = None;
        self.settings_tab = SettingsTab::System;
        self.navigate(NavPage::Settings, cx);
    }

    /// True when the engine captures System Audio via endpoint loopback (no echo of isolated apps).
    pub(crate) fn system_loopback_is_isolated(&self) -> bool {
        system_loopback_isolated(&self.devices, &self.state)
    }

    pub(crate) fn system_loopback_echo_risk(&self) -> bool {
        system_loopback_echo_risk(&self.devices, &self.state)
    }

    /// Pins My Mix (A1) to real speakers/headphones, then makes `sink_id` the Windows default
    /// so System Audio is captured from that sink alone and isolated apps never echo into it.
    pub(crate) fn isolate_system_audio(
        &mut self,
        sink_id: String,
        sink_name: String,
        cx: &mut Context<Self>,
    ) {
        let Some(my_mix) = my_mix_target_for_isolation(&self.devices, &self.state, &sink_id) else {
            self.push_toast(
                "Pick your headphones/speakers for My Mix first before isolating System Audio.",
                ToastKind::Error,
                cx,
            );
            return;
        };
        if self.state.master.monitor.output_device_id.as_deref() != Some(my_mix.as_str()) {
            let res = self.service.update_banana_bus(
                BananaBus::A1,
                BusPatch {
                    output_device_id: Some(my_mix),
                    ..Default::default()
                },
            );
            if self.commit(res, cx).is_none() {
                return;
            }
        }
        self.set_windows_default_output(sink_id, cx, move |view, cx| {
            view.route_system_audio_to_my_mix(cx);
            view.push_toast(
                format!(
                    "System Audio isolated via {sink_name}. Isolated apps like Discord won't echo."
                ),
                ToastKind::Success,
                cx,
            );
        });
    }

    /// Moves the Windows default back to physical speakers/headphones (System Audio unisolated).
    pub(crate) fn restore_physical_windows_default(&mut self, cx: &mut Context<Self>) {
        let Some((id, name)) = physical_restore_target(&self.devices, &self.state)
            .map(|d| (d.id.clone(), d.name.clone()))
        else {
            self.push_toast(
                "No physical speakers or headphones found to restore as the Windows default.",
                ToastKind::Error,
                cx,
            );
            return;
        };
        self.set_windows_default_output(id, cx, move |view, cx| {
            view.push_toast(
                format!("Windows default output restored to {name}."),
                ToastKind::Info,
                cx,
            );
        });
    }

    /// Switches the Windows default playback device off the UI thread (COM runs on an MTA
    /// helper inside the backend), then refreshes devices and runs `done` on success.
    fn set_windows_default_output(
        &mut self,
        device_id: String,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        let audio = self.audio.clone();
        let target_id = device_id.clone();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let result = bg
                .spawn(async move {
                    audio
                        .set_default_playback_endpoint(&device_id)
                        .and_then(|()| audio.list_devices())
                })
                .await;
            let _ = this.update(cx, |view, cx| match result {
                Ok(devices) => {
                    view.devices = devices;
                    let _ = view.service.clear_isolated_apps_on_device(&target_id);
                    view.state = view.service.state_snapshot();
                    done(view, cx);
                    cx.notify();
                }
                Err(err) => view.push_toast(
                    format!("Couldn't change the Windows default output: {err}"),
                    ToastKind::Error,
                    cx,
                ),
            });
        })
        .detach();
    }

    /// Makes sure a System Audio channel exists and is heard on My Mix.
    fn route_system_audio_to_my_mix(&mut self, cx: &mut Context<Self>) {
        let channels = &self.state.channels;
        let existing = channels
            .iter()
            .find(|c| c.source == AudioSource::DefaultSystemLoopback)
            .or_else(|| channels.iter().find(|c| c.kind == ChannelKind::System))
            .map(|c| c.id);
        let Some(id) = existing else {
            self.add_channel_with_source(
                "System",
                ChannelKind::System,
                AudioSource::DefaultSystemLoopback,
                cx,
            );
            return;
        };
        let res = self.service.update_channel(
            id,
            ChannelPatch {
                source: Some(AudioSource::DefaultSystemLoopback),
                route_to_monitor: Some(true),
                ..Default::default()
            },
        );
        self.commit(res, cx);
    }

    // --- Master bus actions ---

    pub(crate) fn set_bus_gain(&mut self, bus: BananaBus, gain_db: f32, cx: &mut Context<Self>) {
        let next = gain_db.clamp(MIN_GAIN_DB, MAX_GAIN_DB);
        if (self.state.master.bus(bus).gain_db - next).abs() < 0.05 {
            return;
        }
        let res = self.service.update_banana_bus(
            bus,
            BusPatch {
                gain_db: Some(next),
                ..Default::default()
            },
        );
        self.commit(res, cx);
    }

    pub(crate) fn bus_slider_input(
        &mut self,
        bus: BananaBus,
        input: SliderInput,
        cx: &mut Context<Self>,
    ) {
        let current = self.state.master.bus(bus).gain_db;
        let next = match input {
            SliderInput::Set(r) => ratio_to_gain_db(r),
            SliderInput::Step(d) => ((current.max(-60.0) + d) * 10.0).round() / 10.0,
            SliderInput::Reset => 0.0,
        };
        self.set_bus_gain(bus, next, cx);
    }

    pub(crate) fn toggle_bus_mute(&mut self, bus: BananaBus, cx: &mut Context<Self>) {
        let muted = self.state.master.bus(bus).muted;
        let res = self.service.update_banana_bus(
            bus,
            BusPatch {
                muted: Some(!muted),
                ..Default::default()
            },
        );
        self.commit(res, cx);
    }

    pub(crate) fn set_bus_device(
        &mut self,
        bus: BananaBus,
        device: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let cleaned = device
            .map(|id| id.trim().to_owned())
            .filter(|id| !id.is_empty());
        // Only persist A2 as Wave Link's Secondary Speakers while outside Voicemeeter mode;
        // Potato's A2 is an independent hardware bus and must never bleed into Wave Link.
        if bus == BananaBus::A2 && !self.state.master.voicemeeter_mode {
            self.settings.secondary_speakers_device_id = cleaned.clone();
            self.save_user_settings();
        }
        let res = self.service.update_banana_bus(
            bus,
            BusPatch {
                output_device_id: Some(cleaned.unwrap_or_default()),
                ..Default::default()
            },
        );
        self.commit(res, cx);
    }

    pub(crate) fn set_audition_mode(&mut self, mode: AuditionMode, cx: &mut Context<Self>) {
        let res = self.service.set_audition_mode(mode);
        self.commit(res, cx);
    }

    pub(crate) fn set_audition_target(&mut self, target: AuditionTarget, cx: &mut Context<Self>) {
        let res = self.service.set_audition_target(target);
        self.commit(res, cx);
    }

    pub(crate) fn set_dual_output_mode(&mut self, mode: DualOutputMode, cx: &mut Context<Self>) {
        self.settings.dual_output_mode = mode;
        self.save_user_settings();
        if self.state.master.voicemeeter_mode {
            cx.notify();
            return;
        }
        let res = self.service.set_dual_output_mode(mode);
        self.commit(res, cx);
    }

    /// Keeps the live mixer's Dual Physical Output state (mirror flag, active mode, A2 device)
    /// aligned with `UserSettings` across profile switches, studio resets, and Wave Link switches.
    fn sync_dual_output_to_service(&mut self) {
        let live = self.service.state_snapshot();
        if live.master.voicemeeter_mode {
            return;
        }
        let desired_a2 = self
            .settings
            .secondary_speakers_device_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let needs_sync = !live.master.dual_output_mirror_audition
            || live.master.dual_output_mode != self.settings.dual_output_mode
            || live.master.a2.output_device_id != desired_a2;
        if needs_sync {
            let _ = self.service.update_banana_bus(
                BananaBus::A2,
                BusPatch {
                    output_device_id: Some(desired_a2.unwrap_or_default()),
                    dual_output_mode: Some(self.settings.dual_output_mode),
                    dual_output_mirror_audition: Some(true),
                    ..Default::default()
                },
            );
            self.state = self.service.state_snapshot();
        }
    }

    pub(crate) fn set_secondary_speakers_device(
        &mut self,
        device: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let cleaned = device
            .map(|id| id.trim().to_owned())
            .filter(|id| !id.is_empty());
        self.settings.secondary_speakers_device_id = cleaned.clone();
        self.save_user_settings();
        // Never overwrite Potato's independent A2 hardware bus or re-enable dual-output mirroring.
        if self.state.master.voicemeeter_mode {
            cx.notify();
            return;
        }
        let res = self.service.update_banana_bus(
            BananaBus::A2,
            BusPatch {
                output_device_id: Some(cleaned.unwrap_or_default()),
                dual_output_mode: Some(self.settings.dual_output_mode),
                dual_output_mirror_audition: Some(true),
                ..Default::default()
            },
        );
        self.commit(res, cx);
    }

    pub(crate) fn switch_to_wavelink_workspace(&mut self, cx: &mut Context<Self>) {
        let state_path = default_state_path();
        if self.state.master.voicemeeter_mode {
            if let Err(err) = save_workspace_snapshot(
                &state_path,
                MixerWorkspace::Voicemeeter,
                &self.state.to_snapshot(),
            ) {
                warn!("could not save Voicemeeter workspace snapshot: {err}");
            }
            self.settings.voicemeeter_pro_mode = Some(self.settings.pro_mode);
            let snap = resolve_wavelink_restore_snapshot(&state_path, &self.service);
            if let Err(err) = self.service.replace_mixer_snapshot(snap, None) {
                self.push_toast(err.to_string(), ToastKind::Error, cx);
                return;
            }
            self.sync_dual_output_to_service();
            let wl_pro = self.settings.effective_pro_mode(false);
            self.settings.pro_mode = wl_pro;
            self.prefs.ui_mode = if wl_pro { UiMode::Pro } else { UiMode::Simple };
            self.state = self.service.state_snapshot();
        }
        self.settings.voicemeeter_mode = false;
        self.settings.set_mixer_layout(MixerLayout::Matrix);
        self.matrix_page_scroll.set_offset(point(px(0.0), px(0.0)));
        self.matrix_mix_scroll.set_offset(point(px(0.0), px(0.0)));
        self.popover = None;
        self.apps_modal_channel = None;
        self.focused_field = None;
        self.recording_hotkey = None;
        self.mix_list_filter = MixKindFilter::All;
        self.diagnostic_banner_dismissed = false;
        self.page_nonce = self.page_nonce.wrapping_add(1);
        self.ensure_valid_selection();
        self.save_user_settings();
        flush_mixer_state(&self.service, &state_path);
        self.sync_sessions_poll_timer(cx);
        self.sync_meter_store(cx);
        cx.notify();
    }

    pub(crate) fn switch_to_voicemeeter_workspace(&mut self, cx: &mut Context<Self>) {
        let state_path = default_state_path();
        if !self.state.master.voicemeeter_mode {
            if let Err(err) = save_workspace_snapshot(
                &state_path,
                MixerWorkspace::WaveLink,
                &self.state.to_snapshot(),
            ) {
                warn!("could not save Wave Link workspace snapshot: {err}");
            }
            self.settings.wavelink_pro_mode = Some(self.settings.pro_mode);
            let loaded = match load_workspace_snapshot(&state_path, MixerWorkspace::Voicemeeter) {
                Ok(found) => found,
                Err(err) => {
                    warn!("ignoring unreadable Voicemeeter workspace snapshot: {err}");
                    None
                }
            };
            if let Some(mut snap) = loaded {
                snap.master.voicemeeter_mode = true;
                snap.master.dual_output_mirror_audition = false;
                if let Err(err) = self.service.replace_mixer_snapshot(snap, None) {
                    self.push_toast(err.to_string(), ToastKind::Error, cx);
                    return;
                }
            } else {
                match self.service.apply_voicemeeter_potato_preset() {
                    Ok(next) => {
                        if let Err(err) = save_workspace_snapshot(
                            &state_path,
                            MixerWorkspace::Voicemeeter,
                            &next.to_snapshot(),
                        ) {
                            warn!("could not save initial Voicemeeter workspace snapshot: {err}");
                        }
                        self.profiles = self.service.list_profiles().unwrap_or_default();
                    }
                    Err(err) => {
                        self.push_toast(err.to_string(), ToastKind::Error, cx);
                        return;
                    }
                }
            }
            let vm_pro = self.settings.effective_pro_mode(true);
            self.settings.pro_mode = vm_pro;
            self.prefs.ui_mode = if vm_pro { UiMode::Pro } else { UiMode::Simple };
            self.state = self.service.state_snapshot();
        }
        self.settings.voicemeeter_mode = true;
        self.settings.set_mixer_layout(MixerLayout::Vertical);
        self.popover = None;
        self.apps_modal_channel = None;
        self.focused_field = None;
        self.recording_hotkey = None;
        self.mix_list_filter = MixKindFilter::All;
        self.diagnostic_banner_dismissed = false;
        self.page_nonce = self.page_nonce.wrapping_add(1);
        self.ensure_valid_selection();
        self.save_user_settings();
        flush_mixer_state(&self.service, &state_path);
        self.refresh_endpoint_sessions(cx);
        self.sync_sessions_poll_timer(cx);
        self.sync_meter_store(cx);
        cx.notify();
    }

    pub(crate) fn set_mixer_layout(&mut self, layout: MixerLayout, cx: &mut Context<Self>) {
        if layout == MixerLayout::Matrix {
            self.switch_to_wavelink_workspace(cx);
            return;
        }
        self.switch_to_voicemeeter_workspace(cx);
    }

    pub(crate) fn set_potato_apps_display(
        &mut self,
        mode: PotatoAppsDisplay,
        cx: &mut Context<Self>,
    ) {
        if self.settings.potato_apps_display != mode {
            self.settings.potato_apps_display = mode;
            self.save_user_settings();
            cx.notify();
        }
    }

    pub(crate) fn toggle_potato_studio_dock(&mut self, cx: &mut Context<Self>) {
        self.settings.potato_studio_dock = !self.settings.potato_studio_dock;
        self.save_user_settings();
        self.sync_selected_spectrum_channel();
        cx.notify();
    }

    pub(crate) fn set_potato_spectrum_style(
        &mut self,
        style: SpectrumStyle,
        cx: &mut Context<Self>,
    ) {
        if self.settings.potato_spectrum_style != style {
            self.settings.potato_spectrum_style = style;
            self.save_user_settings();
            self.sync_meter_store(cx);
            cx.notify();
        }
    }

    pub(crate) fn set_potato_spectrum_source(
        &mut self,
        source: SpectrumSource,
        cx: &mut Context<Self>,
    ) {
        if self.settings.potato_spectrum_source != source {
            self.settings.potato_spectrum_source = source;
            self.save_user_settings();
            self.sync_selected_spectrum_channel();
            self.sync_meter_store(cx);
            cx.notify();
        }
    }

    pub(crate) fn open_apps_modal(&mut self, id: ChannelId, cx: &mut Context<Self>) {
        self.popover = None;
        self.fx_sheet = None;
        self.selected_channel = Some(id);
        self.apps_modal_channel = Some(id);
        self.sheet_nonce = self.sheet_nonce.wrapping_add(1);
        self.apps_modal_scroll.set_offset(point(px(0.0), px(0.0)));
        self.refresh_endpoint_sessions(cx);
        cx.notify();
    }

    pub(crate) fn close_apps_modal(&mut self, cx: &mut Context<Self>) {
        self.active_drag = None;
        if self.apps_modal_channel.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn reset_channel_app_sessions(&mut self, id: ChannelId, cx: &mut Context<Self>) {
        let Some(ch) = self.channel(id).cloned() else {
            return;
        };
        let targets: Vec<(String, String, u32)> =
            crate::ui::pages::channel_card::sessions_for_channel(
                &ch,
                &self.state.channels,
                &self.devices,
                &self.endpoint_sessions,
            )
            .into_iter()
            .map(|s| (s.endpoint_id.clone(), s.process_name.clone(), s.pid))
            .collect();
        for (ep, proc_name, pid) in targets {
            self.set_app_session_volume(ep, proc_name, Some(pid), 1.0, cx);
        }
    }

    pub(crate) fn unmute_channel_app_sessions(&mut self, id: ChannelId, cx: &mut Context<Self>) {
        let Some(ch) = self.channel(id).cloned() else {
            return;
        };
        let targets: Vec<(String, String, u32)> =
            crate::ui::pages::channel_card::sessions_for_channel(
                &ch,
                &self.state.channels,
                &self.devices,
                &self.endpoint_sessions,
            )
            .into_iter()
            .filter(|s| s.muted)
            .map(|s| (s.endpoint_id.clone(), s.process_name.clone(), s.pid))
            .collect();
        for (ep, proc_name, pid) in targets {
            self.toggle_app_session_mute(ep, proc_name, Some(pid), cx);
        }
    }

    pub(crate) fn toggle_mini_show_empty(&mut self, cx: &mut Context<Self>) {
        self.mini_show_empty = !self.mini_show_empty;
        cx.notify();
    }

    /// Pure routing diagnostics snapshot (zero COM calls on the UI thread).
    pub(crate) fn routing_diagnostics(&self) -> crate::domain::models::RoutingDiagnostics {
        crate::domain::analyze_routing_diagnostics(&self.state, &self.devices)
    }

    pub(crate) fn dismiss_diagnostic_banner(&mut self, cx: &mut Context<Self>) {
        if !self.diagnostic_banner_dismissed {
            self.diagnostic_banner_dismissed = true;
            cx.notify();
        }
    }

    pub(crate) fn auto_separate_running_apps(&mut self, cx: &mut Context<Self>) {
        if self.separating_apps {
            return;
        }
        self.separating_apps = true;
        let prev_diag = self.routing_diagnostics();
        cx.notify();

        let service = self.service.clone();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let res = bg
                .spawn(async move {
                    let summary = service.auto_separate_apps().map_err(|e| e.to_string())?;
                    let devices = service.list_devices().ok();
                    Ok::<_, String>((summary, devices))
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.separating_apps = false;
                match res {
                    Ok((summary, devices)) => {
                        if let Some(devs) = devices {
                            view.devices = devs;
                        }
                        view.state = view.service.state_snapshot();
                        view.ensure_valid_selection();
                        view.sync_meter_store(cx);
                        let next_diag = view.routing_diagnostics();
                        if (
                            next_diag.single_interface_mode,
                            next_diag.system_isolated,
                            next_diag.system_overlap_warning,
                            next_diag.unisolated_app_channels.len(),
                            next_diag.duplicate_loopback_channels.len(),
                            next_diag.output_loopback_conflicts.len(),
                        ) != (
                            prev_diag.single_interface_mode,
                            prev_diag.system_isolated,
                            prev_diag.system_overlap_warning,
                            prev_diag.unisolated_app_channels.len(),
                            prev_diag.duplicate_loopback_channels.len(),
                            prev_diag.output_loopback_conflicts.len(),
                        ) {
                            view.diagnostic_banner_dismissed = false;
                        }
                        flush_mixer_state(&view.service, &default_state_path());
                        let total = summary.created_channels + summary.bound_existing_channels;
                        let (msg, kind) = if total > 0 {
                            let text =
                                if summary.isolated_count > 0 && summary.unisolated_count == 0 {
                                    format!(
                                        "Separated {total} app{} · {} isolated",
                                        if total == 1 { "" } else { "s" },
                                        summary.isolated_count
                                    )
                                } else if summary.isolated_count > 0 {
                                    format!(
                                    "Separated {total} app{} · {} isolated, {} stream-safe off A1",
                                    if total == 1 { "" } else { "s" },
                                    summary.isolated_count,
                                    summary.unisolated_count
                                )
                                } else {
                                    format!(
                                        "Separated {total} app{} (Stream-safe off A1)",
                                        if total == 1 { "" } else { "s" }
                                    )
                                };
                            (text, ToastKind::Success)
                        } else if summary.skipped_already_bound > 0 {
                            (
                                "All running apps already separated".to_owned(),
                                ToastKind::Info,
                            )
                        } else {
                            (
                                "No active audio apps found to separate".to_owned(),
                                ToastKind::Info,
                            )
                        };
                        view.push_toast(msg, kind, cx);
                        view.refresh_endpoint_sessions(cx);
                    }
                    Err(err) => {
                        view.push_toast(
                            format!("Auto-separate failed: {err}"),
                            ToastKind::Error,
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn apply_voicemeeter_potato_preset(&mut self, cx: &mut Context<Self>) {
        let state_path = default_state_path();
        if !self.state.master.voicemeeter_mode {
            if let Err(err) = save_workspace_snapshot(
                &state_path,
                MixerWorkspace::WaveLink,
                &self.state.to_snapshot(),
            ) {
                warn!("could not save Wave Link workspace before Potato preset: {err}");
            }
            self.settings.wavelink_pro_mode = Some(self.settings.pro_mode);
        }
        let service = self.service.clone();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let res = bg
                .spawn(async move {
                    service
                        .apply_voicemeeter_potato_preset()
                        .map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update(cx, |view, cx| match res {
                Ok(next) => {
                    if let Err(err) = save_workspace_snapshot(
                        &state_path,
                        MixerWorkspace::Voicemeeter,
                        &next.to_snapshot(),
                    ) {
                        warn!("could not save Voicemeeter workspace after Potato preset: {err}");
                    }
                    view.settings.voicemeeter_mode = true;
                    view.settings.voicemeeter_pro_mode = Some(true);
                    if view.settings.effective_mixer_layout() != MixerLayout::Vertical {
                        view.settings.set_mixer_layout(MixerLayout::Vertical);
                        view.page_nonce = view.page_nonce.wrapping_add(1);
                    }
                    view.prefs.ui_mode = UiMode::Pro;
                    view.settings.pro_mode = true;
                    view.popover = None;
                    view.apps_modal_channel = None;
                    view.focused_field = None;
                    view.save_user_settings();
                    flush_mixer_state(&view.service, &state_path);
                    view.sync_from_service(cx);
                    view.push_toast(
                        "Voicemeeter Potato layout loaded (A1-A5 / B1-B3); previous mix backed up",
                        ToastKind::Success,
                        cx,
                    );
                    view.refresh_endpoint_sessions(cx);
                    view.sync_sessions_poll_timer(cx);
                }
                Err(err) => {
                    view.push_toast(
                        format!("Voicemeeter Potato preset failed: {err}"),
                        ToastKind::Error,
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    pub(crate) fn set_auto_separate_apps_on_launch(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        self.settings.auto_separate_apps_on_launch = enabled;
        self.save_user_settings();
        cx.notify();
    }

    pub(crate) fn set_low_resource_mode(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.settings.low_resource_mode = enabled;
        self.eco_mode.set(enabled);
        self.service
            .set_telemetry_power_mode(enabled, self.ui_hidden.get());
        self.meter_store.update(cx, |store, cx| {
            store.set_eco_mode(enabled);
            cx.notify();
        });
        self.save_user_settings();
        self.push_toast(
            if enabled {
                "Low-Resource / Eco Laptop Mode on · 15 Hz meters, spectrum FFT off"
            } else {
                "Low-Resource / Eco Laptop Mode off · full 60 Hz meters & spectrum"
            },
            ToastKind::Info,
            cx,
        );
        cx.notify();
    }

    pub(crate) fn fix_routing_overlap(&mut self, cx: &mut Context<Self>) {
        let diag = self.routing_diagnostics();
        let only_system_overlap = diag.system_overlap_warning
            && diag.duplicate_loopback_channels.is_empty()
            && diag.output_loopback_conflicts.is_empty();
        if only_system_overlap {
            if let (Some(sink_id), Some(sink_name)) = (
                diag.recommended_system_sink_id,
                diag.recommended_system_sink_name,
            ) {
                self.isolate_system_audio(sink_id, sink_name, cx);
                return;
            }
        }
        match self.service.fix_routing_conflicts() {
            Ok(0) => {
                self.push_toast("No active routing conflicts found", ToastKind::Info, cx);
            }
            Ok(fixes) => {
                self.diagnostic_banner_dismissed = false;
                flush_mixer_state(&self.service, &default_state_path());
                self.sync_from_service(cx);
                self.push_toast(
                    format!(
                        "Resolved {fixes} routing overlap{}",
                        if fixes == 1 { "" } else { "s" }
                    ),
                    ToastKind::Success,
                    cx,
                );
            }
            Err(err) => {
                self.push_toast(
                    format!("Couldn't fix routing conflicts: {err}"),
                    ToastKind::Error,
                    cx,
                );
            }
        }
    }

    pub(crate) fn toggle_discord_stream_safe(&mut self, cx: &mut Context<Self>) {
        let next = !self.state.master.discord_stream_safe;
        match self.service.set_discord_stream_safe(next) {
            Ok(summary) => {
                flush_mixer_state(&self.service, &default_state_path());
                self.engine_status = self.service.engine_status();
                self.sync_from_service(cx);
                let msg = if !summary.enabled {
                    "Discord Stream Safe turned off".to_owned()
                } else if summary.exclusive_monitor_active {
                    "Discord Safe ON · Exclusive Monitor prevents screen-share voice & game feedback"
                        .to_owned()
                } else {
                    "Discord Safe ON · Shared Direct Passthrough keeps voice & games feedback-free"
                        .to_owned()
                };
                self.push_toast(msg, ToastKind::Success, cx);
            }
            Err(err) => {
                self.push_toast(
                    format!("Couldn't toggle Discord Stream Safe: {err}"),
                    ToastKind::Error,
                    cx,
                );
            }
        }
    }

    pub(crate) fn set_audiophile_mode(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.settings.audiophile_mode = enabled;
        if enabled {
            // Bit-transparent 0 dB listening: bypass coloration on Music & System channels
            // while keeping Mic & Voice Chat vocal processing intact.
            let targets: Vec<ChannelId> = self
                .state
                .channels
                .iter()
                .filter(|c| matches!(c.kind, ChannelKind::Music | ChannelKind::System))
                .map(|c| c.id)
                .collect();
            for ch_id in targets {
                if let Some(ch) = self.channel(ch_id).cloned() {
                    let mut dsp = ch.dsp_chain;
                    dsp.dsp_bypass = true;
                    let mut ip = ch.intellipan;
                    ip.enabled = false;
                    let _ = self.service.update_channel(
                        ch_id,
                        ChannelPatch {
                            dsp_chain: Some(dsp),
                            intellipan: Some(ip),
                            ..Default::default()
                        },
                    );
                }
            }
            if self.draft_sample_rate < 48_000 {
                self.draft_sample_rate = 48_000;
            }
            self.state = self.service.state_snapshot();
            self.push_toast(
                "Audiophile Mode on · Bit-transparent listening active",
                ToastKind::Success,
                cx,
            );
        } else {
            self.push_toast("Audiophile Mode disabled", ToastKind::Info, cx);
        }
        self.save_user_settings();
        cx.notify();
    }

    // --- Engine, profiles, recorder ---

    pub(crate) fn toggle_audio_engine(&mut self, cx: &mut Context<Self>) {
        let running = self.service.engine_status().running;
        let res = if running {
            self.audio.stop()
        } else {
            self.audio
                .start(&self.state.engine, &self.service.state_snapshot())
        };
        if self.commit(res, cx).is_some() {
            let msg = if running {
                "Audio engine stopped"
            } else {
                "Audio engine started"
            };
            self.push_toast(msg, ToastKind::Info, cx);
        }
        self.engine_status = self.service.engine_status();
        if !self.engine_status.running {
            self.meter_store.update(cx, |store, cx| {
                store.clear_snapshot();
                cx.notify();
            });
        }
    }

    pub(crate) fn activate_profile(&mut self, name: &str, cx: &mut Context<Self>) {
        let state_path = default_state_path();
        let outgoing_ws = if self.state.master.voicemeeter_mode {
            MixerWorkspace::Voicemeeter
        } else {
            MixerWorkspace::WaveLink
        };
        if let Err(err) =
            save_workspace_snapshot(&state_path, outgoing_ws, &self.state.to_snapshot())
        {
            warn!("could not back up active workspace before profile switch: {err}");
        }
        let res = self.service.activate_profile(name);
        if self.commit(res, cx).is_some() {
            let vm = self.state.master.voicemeeter_mode;
            self.settings.voicemeeter_mode = vm;
            self.settings.set_mixer_layout(if vm {
                MixerLayout::Vertical
            } else {
                MixerLayout::Matrix
            });
            let pro = self.settings.effective_pro_mode(vm);
            self.settings.pro_mode = pro;
            self.prefs.ui_mode = if pro { UiMode::Pro } else { UiMode::Simple };
            self.apps_modal_channel = None;
            self.mix_list_filter = MixKindFilter::All;
            self.sync_dual_output_to_service();
            self.save_user_settings();
            flush_mixer_state(&self.service, &state_path);
            self.profiles = self.service.list_profiles().unwrap_or_default();
            self.sync_sessions_poll_timer(cx);
            if self.should_poll_endpoint_sessions() {
                self.refresh_endpoint_sessions(cx);
            }
            self.sync_meter_store(cx);
            self.push_toast(format!("Switched to {name}"), ToastKind::Success, cx);
        }
    }

    pub(crate) fn save_mix(&mut self, as_new: bool, cx: &mut Context<Self>) {
        let name = match (&self.state.active_profile, as_new) {
            (Some(active), false) => active.clone(),
            _ => unique_name("My Mix", self.profiles.iter().map(|p| p.name.as_str())),
        };
        let res = self.service.save_profile(&name);
        if self.commit(res, cx).is_some() {
            self.profiles = self.service.list_profiles().unwrap_or_default();
            self.push_toast(format!("Saved {name}"), ToastKind::Success, cx);
        }
    }

    pub(crate) fn reset_studio(&mut self, cx: &mut Context<Self>) {
        let state_path = default_state_path();
        if self.state.master.voicemeeter_mode {
            let fresh_vm = MixerState::voicemeeter_potato_preset(&self.devices).to_snapshot();
            let res = self.service.replace_mixer_snapshot(fresh_vm, None);
            if self.commit(res, cx).is_some() {
                self.settings.voicemeeter_mode = true;
                self.settings.set_mixer_layout(MixerLayout::Vertical);
                self.apps_modal_channel = None;
                self.save_user_settings();
                flush_mixer_state(&self.service, &state_path);
                self.refresh_endpoint_sessions(cx);
                self.sync_sessions_poll_timer(cx);
                self.push_toast("Potato workspace defaults restored", ToastKind::Success, cx);
            }
            return;
        }
        let res = self.service.reset_to_default_studio();
        if self.commit(res, cx).is_some() {
            self.settings.voicemeeter_mode = false;
            self.settings.set_mixer_layout(MixerLayout::Matrix);
            self.apps_modal_channel = None;
            self.save_user_settings();
            self.sync_dual_output_to_service();
            flush_mixer_state(&self.service, &state_path);
            self.push_toast("Wave Link defaults restored", ToastKind::Success, cx);
        }
    }

    pub(crate) fn recordings_dir(&self) -> PathBuf {
        if !self.recorder.recordings_dir.trim().is_empty() {
            PathBuf::from(&self.recorder.recordings_dir)
        } else if let Some(dir) = self
            .settings
            .recordings_dir
            .as_deref()
            .filter(|d| !d.trim().is_empty())
        {
            PathBuf::from(dir)
        } else {
            PathBuf::from(DEFAULT_RECORDINGS_DIR)
        }
    }

    pub(crate) fn toggle_recording(&mut self, cx: &mut Context<Self>) {
        let res = if self.recorder.is_recording {
            self.service.stop_recording()
        } else {
            let src = self.effective_record_source();
            self.record_source = src;
            self.service
                .start_recording_source(src, self.record_bit_depth)
        };
        if let Some(status) = self.commit(res, cx) {
            if !status.is_recording {
                if let Some(file) = status.last_file.as_deref() {
                    self.push_toast(format!("Saved {file}"), ToastKind::Success, cx);
                }
                self.recordings = list_recordings(&self.recordings_dir());
            }
            self.recorder = status;
        }
        self.sync_recorder_timer(cx);
    }

    /// The only periodic timer in the UI: a 1 s tick that exists strictly while recording.
    fn sync_recorder_timer(&mut self, cx: &mut Context<Self>) {
        if !self.recorder.is_recording {
            self._rec_task = None;
            return;
        }
        self._rec_task = Some(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let still_recording = this
                .update(cx, |view, cx| {
                    view.recorder = view.service.recorder_status();
                    cx.notify();
                    view.recorder.is_recording
                })
                .unwrap_or(false);
            if !still_recording {
                break;
            }
        }));
    }

    pub(crate) fn set_record_source(&mut self, source: RecordingSource, cx: &mut Context<Self>) {
        if !self.recorder.is_recording {
            self.record_source = source;
            self.sync_meter_store(cx);
            cx.notify();
        }
    }

    pub(crate) fn set_record_bit_depth(&mut self, depth: WavBitDepth, cx: &mut Context<Self>) {
        if !self.recorder.is_recording {
            self.record_bit_depth = depth;
            cx.notify();
        }
    }

    pub(crate) fn refresh_recordings(&mut self, cx: &mut Context<Self>) {
        self.recordings = list_recordings(&self.recordings_dir());
        cx.notify();
    }

    pub(crate) fn preview_recording(
        &mut self,
        file_name: &str,
        path: &str,
        cx: &mut Context<Self>,
    ) {
        self.service.stop_soundboard();
        match self.service.play_wav_file(Path::new(path)) {
            Ok(()) => {
                self.previewing_recording = Some(file_name.to_owned());
                cx.notify();
            }
            Err(err) => self.push_toast(err.to_string(), ToastKind::Error, cx),
        }
    }

    pub(crate) fn stop_preview(&mut self, cx: &mut Context<Self>) {
        self.service.stop_soundboard();
        self.previewing_recording = None;
        cx.notify();
    }

    pub(crate) fn delete_recording(&mut self, file_name: &str, cx: &mut Context<Self>) {
        if self.previewing_recording.as_deref() == Some(file_name) {
            self.stop_preview(cx);
        }
        let dir = self.recordings_dir();
        match delete_recording_file(&dir, file_name) {
            Ok(()) => {
                self.recordings = list_recordings(&dir);
                self.push_toast(format!("Deleted {file_name}"), ToastKind::Info, cx);
                cx.notify();
            }
            Err(err) => self.push_toast(err.to_string(), ToastKind::Error, cx),
        }
    }

    pub(crate) fn open_recordings_folder(&mut self, cx: &mut Context<Self>) {
        let dir = self.recordings_dir();
        let _ = std::fs::create_dir_all(&dir);
        open_path_in_shell(&dir, "recordings folder", self, cx);
    }

    // --- Settings & Preferences ---

    pub(crate) fn save_user_settings(&self) {
        self.close_to_tray_flag.set(self.settings.close_to_tray);
        if let Err(err) = save_settings(&self.settings_path, &self.settings) {
            warn!("could not persist UserSettings: {err}");
        }
        if let Err(err) = self.prefs.save(&prefs_path()) {
            warn!("could not persist UI preferences: {err}");
        }
    }

    pub(crate) fn set_ui_mode(&mut self, mode: UiMode, cx: &mut Context<Self>) {
        let pro = mode == UiMode::Pro;
        let changed = self.prefs.ui_mode != mode || self.settings.pro_mode != pro;
        let slot = if self.state.master.voicemeeter_mode {
            &mut self.settings.voicemeeter_pro_mode
        } else {
            &mut self.settings.wavelink_pro_mode
        };
        let slot_changed = *slot != Some(pro);
        if changed || slot_changed {
            self.prefs.ui_mode = mode;
            self.settings.pro_mode = pro;
            *slot = Some(pro);
            if changed {
                self.popover = None;
                self.focused_field = None;
            }
            self.save_user_settings();
            self.sync_meter_store(cx);
            cx.notify();
        }
    }

    pub(crate) fn set_theme(&mut self, theme: ThemeId, cx: &mut Context<Self>) {
        let current = self.settings.effective_theme();
        if current != theme || self.settings.theme_id != Some(theme) {
            if current.is_dark() {
                self.last_dark_theme = Some(current);
            }
            self.settings.set_theme(theme);
            self.prefs.appearance = if theme.is_dark() {
                Appearance::Dark
            } else {
                Appearance::Light
            };
            self.save_user_settings();
            self.sync_meter_store(cx);
            cx.notify();
        }
    }

    pub(crate) fn set_accent_color(&mut self, accent: AccentColor, cx: &mut Context<Self>) {
        if self.settings.accent_color != accent {
            self.settings.accent_color = accent;
            self.save_user_settings();
            self.sync_meter_store(cx);
            cx.notify();
        }
    }

    /// Header button: flips between the active dark theme and its light counterpart.
    pub(crate) fn toggle_appearance(&mut self, cx: &mut Context<Self>) {
        let next = self
            .settings
            .effective_theme()
            .appearance_flip(self.last_dark_theme);
        self.set_theme(next, cx);
        self.push_toast(
            format!("Theme · {}", next.display_name()),
            ToastKind::Info,
            cx,
        );
    }

    pub(crate) fn sync_global_hotkeys(&self) {
        if let Some(hk) = &self.hotkeys {
            hk.update_bindings(&self.settings.keybinds);
        }
    }

    pub(crate) fn start_recording_hotkey(&mut self, action: HotkeyAction, cx: &mut Context<Self>) {
        self.focused_field = None;
        if self.recording_hotkey == Some(action) {
            self.recording_hotkey = None;
        } else {
            self.recording_hotkey = Some(action);
        }
        cx.notify();
    }

    pub(crate) fn set_hotkey_binding(
        &mut self,
        action: HotkeyAction,
        modifiers: u32,
        vk: u32,
        cx: &mut Context<Self>,
    ) {
        let label = format_hotkey_label(modifiers, vk);
        let entry = KeybindEntry {
            action,
            modifiers,
            vk,
            label: label.clone(),
        };
        if let Some(slot) = self
            .settings
            .keybinds
            .iter_mut()
            .find(|e| e.action == action)
        {
            *slot = entry;
        } else {
            self.settings.keybinds.push(entry);
        }
        self.recording_hotkey = None;
        self.save_user_settings();
        self.sync_global_hotkeys();
        let msg = if vk == 0 {
            "Keybind cleared".to_owned()
        } else {
            format!("Bound shortcut: {label}")
        };
        self.push_toast(msg, ToastKind::Success, cx);
        cx.notify();
    }

    pub(crate) fn clear_hotkey(&mut self, action: HotkeyAction, cx: &mut Context<Self>) {
        self.set_hotkey_binding(action, 0, 0, cx);
    }

    pub(crate) fn reset_hotkeys_to_defaults(&mut self, cx: &mut Context<Self>) {
        self.recording_hotkey = None;
        self.settings.keybinds = default_keybinds();
        self.save_user_settings();
        self.sync_global_hotkeys();
        self.push_toast("Global keybinds reset to defaults", ToastKind::Success, cx);
        cx.notify();
    }

    /// Dispatches a live OS global hotkey action through `MixerView` so UI state & toasts stay in sync.
    pub(crate) fn handle_global_hotkey(&mut self, action: HotkeyAction, cx: &mut Context<Self>) {
        match action {
            HotkeyAction::ToggleMicMute => {
                if let Some(id) = self.mic_or_first_channel_id() {
                    self.toggle_channel_mute_all(id, cx);
                }
            }
            HotkeyAction::CycleAudition => {
                let next = next_audition_mode(self.state.master.effective_audition_mode());
                self.set_audition_mode(next, cx);
            }
            HotkeyAction::CycleDualOutput => {
                if self.has_secondary_speakers() {
                    let next = next_dual_output_mode(self.state.master.dual_output_mode);
                    self.set_dual_output_mode(next, cx);
                } else {
                    self.push_toast(
                        "Pick a distinct Secondary Speakers device in Settings -> Audio to switch outputs",
                        ToastKind::Info,
                        cx,
                    );
                }
            }
            HotkeyAction::ToggleRecording => {
                self.toggle_recording(cx);
            }
            HotkeyAction::TriggerSoundPad(idx) => {
                if let Some(pad_id) = self.sound_pads.get(usize::from(idx)).map(|p| p.id.clone()) {
                    self.trigger_sound_pad(&pad_id, cx);
                }
            }
            HotkeyAction::ToggleMiniMode | HotkeyAction::ShowHideWindow => {}
        }
    }

    pub(crate) fn set_launch_at_startup(&mut self, enabled: bool, cx: &mut Context<Self>) {
        match set_startup_enabled(enabled, self.settings.start_minimized) {
            Ok(()) => {
                self.settings.launch_at_startup = enabled;
                self.save_user_settings();
                self.push_toast(
                    if enabled {
                        "AudTato will launch at Windows startup"
                    } else {
                        "Removed from Windows startup"
                    },
                    ToastKind::Success,
                    cx,
                );
            }
            Err(err) => self.push_toast(err.to_string(), ToastKind::Error, cx),
        }
        cx.notify();
    }

    pub(crate) fn set_start_minimized(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.settings.start_minimized = enabled;
        if self.settings.launch_at_startup {
            if let Err(err) = set_startup_enabled(true, enabled) {
                self.push_toast(err.to_string(), ToastKind::Error, cx);
            }
        }
        self.save_user_settings();
        cx.notify();
    }

    pub(crate) fn apply_engine_settings(&mut self, cx: &mut Context<Self>) {
        let next = AudioEngineConfig {
            sample_rate: self.draft_sample_rate,
            buffer_frames: self.draft_buffer_frames,
            exclusive_mode: self.draft_exclusive_mode,
            safe_buffer_mode: self.draft_safe_buffer_mode,
        };
        let res = self.service.reconfigure_engine(next);
        if self.commit(res, cx).is_some() {
            self.engine_status = self.service.engine_status();
            self.settings.sample_rate = next.sample_rate;
            self.settings.buffer_frames = next.buffer_frames;
            self.settings.exclusive_mode = next.exclusive_mode;
            self.settings.safe_buffer_mode = next.safe_buffer_mode;
            self.save_user_settings();
            self.push_toast(
                format!(
                    "Engine updated: {} Hz · {} frames",
                    next.sample_rate, next.buffer_frames
                ),
                ToastKind::Success,
                cx,
            );
        }
    }

    pub(crate) fn add_vst_scan_path(&mut self, cx: &mut Context<Self>) {
        let cleaned = self.vst_path_draft.trim().trim_matches('"').to_owned();
        if cleaned.is_empty() {
            return;
        }
        if !self
            .settings
            .vst_scan_paths
            .iter()
            .any(|p| p.eq_ignore_ascii_case(&cleaned))
        {
            self.settings.vst_scan_paths.push(cleaned);
            self.service
                .set_plugin_scan_dirs(self.settings.vst_scan_paths.clone());
            self.save_user_settings();
        }
        self.vst_path_draft.clear();
        self.blur_text_field(cx);
        self.push_toast("Added plugin scan folder", ToastKind::Success, cx);
        cx.notify();
    }

    pub(crate) fn remove_vst_scan_path(&mut self, path: &str, cx: &mut Context<Self>) {
        self.settings
            .vst_scan_paths
            .retain(|p| !p.eq_ignore_ascii_case(path));
        self.service
            .set_plugin_scan_dirs(self.settings.vst_scan_paths.clone());
        self.save_user_settings();
        cx.notify();
    }

    // --- Overlays ---

    pub(crate) fn open_popover(
        &mut self,
        kind: PopoverKind,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let needs_apps = matches!(kind, PopoverKind::ChannelSource(_) | PopoverKind::Add);
        self.focused_field = None;
        match &kind {
            PopoverKind::ChannelSource(id) => {
                self.source_picker_tab = self
                    .channel(*id)
                    .map(default_source_picker_tab)
                    .unwrap_or(SourcePickerTab::RunningApps);
            }
            PopoverKind::ChannelMenu(id) => {
                self.rename_draft = self
                    .channel(*id)
                    .map(|c| c.name.clone())
                    .unwrap_or_default();
            }
            PopoverKind::MixMenu(target) => {
                self.rename_draft = match target {
                    MatrixMixTarget::Monitor => self.state.master.monitor_display_name().to_owned(),
                    MatrixMixTarget::Stream => self.state.master.stream_display_name().to_owned(),
                    MatrixMixTarget::Custom(id) => self
                        .state
                        .custom_mixes
                        .iter()
                        .find(|m| m.id == *id)
                        .map(|m| m.name.clone())
                        .unwrap_or_default(),
                };
            }
            PopoverKind::AddMix => {
                self.new_mix_name_draft.clear();
                self.focused_field = Some(TextFieldId::NewMixName);
            }
            PopoverKind::ChannelEffects(id) => {
                self.selected_channel = Some(*id);
                self.plugin_search.clear();
                if self.plugin_catalog.is_none()
                    && !self.scanning_plugins
                    && !self.plugin_auto_scanned
                {
                    self.plugin_auto_scanned = true;
                    self.scan_plugins_async(cx);
                }
            }
            PopoverKind::ChannelTrims(id) => {
                self.selected_channel = Some(*id);
            }
            _ => {}
        }
        self.popover = Some((kind, at));
        self.popover_nonce = self.popover_nonce.wrapping_add(1);
        self.reset_popover_scroll();
        if needs_apps {
            self.source_search.clear();
            self.refresh_audio_apps(cx);
        }
        cx.notify();
    }

    pub(crate) fn close_popover(&mut self, cx: &mut Context<Self>) {
        if let Some((closed, _)) = self.popover.take() {
            if matches!(
                self.focused_field,
                Some(
                    TextFieldId::SourceSearch
                        | TextFieldId::PluginSearch
                        | TextFieldId::NewMixName
                        | TextFieldId::MixRename(_)
                        | TextFieldId::BuiltinMixRename(_)
                )
            ) || (matches!(closed, PopoverKind::ChannelMenu(_))
                && matches!(self.focused_field, Some(TextFieldId::ChannelRename(_))))
            {
                self.focused_field = None;
            }
            cx.notify();
        }
    }

    pub(crate) fn open_fx(&mut self, id: ChannelId, cx: &mut Context<Self>) {
        self.popover = None;
        self.selected_channel = Some(id);
        self.sheet_nonce = self.sheet_nonce.wrapping_add(1);
        self.reset_fx_sheet_scroll();
        self.fx_sheet = Some((id, FxTab::Easy));
        cx.notify();
    }

    pub(crate) fn push_toast(
        &mut self,
        text: impl Into<SharedString>,
        kind: ToastKind,
        cx: &mut Context<Self>,
    ) {
        let text = text.into();
        if self.toasts.last().is_some_and(|t| t.text == text) {
            return;
        }
        self.next_toast_id += 1;
        let id = self.next_toast_id;
        self.toasts.push(Toast { id, text, kind });
        if self.toasts.len() > 3 {
            self.toasts.remove(0);
        }
        // One-shot dismissal timer per toast (no idle polling).
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(3_500))
                .await;
            let _ = this.update(cx, |view, cx| {
                view.toasts.retain(|t| t.id != id);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    // --- Single-line text fields & keyboard ---

    pub(crate) fn focus_text_field(&mut self, field: TextFieldId, cx: &mut Context<Self>) {
        self.focused_field = Some(field);
        cx.notify();
    }

    pub(crate) fn blur_text_field(&mut self, cx: &mut Context<Self>) {
        if self.focused_field.take().is_some() {
            cx.notify();
        }
    }

    fn active_text_buf_mut(&mut self, field: TextFieldId) -> &mut String {
        match field {
            TextFieldId::SourceSearch => &mut self.source_search,
            TextFieldId::PluginSearch => &mut self.plugin_search,
            TextFieldId::ChannelRename(_)
            | TextFieldId::MixRename(_)
            | TextFieldId::BuiltinMixRename(_) => &mut self.rename_draft,
            TextFieldId::PadName => &mut self.pad_name_draft,
            TextFieldId::PadPath => &mut self.pad_path_draft,
            TextFieldId::NewMixName => &mut self.new_mix_name_draft,
            TextFieldId::VstScanPath => &mut self.vst_path_draft,
        }
    }

    fn handle_text_field_key(
        &mut self,
        field: TextFieldId,
        event: &KeyDownEvent,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        let mods = &event.keystroke.modifiers;

        if key.eq_ignore_ascii_case("escape") {
            self.focused_field = None;
            if self.popover.is_some()
                && matches!(
                    field,
                    TextFieldId::SourceSearch
                        | TextFieldId::PluginSearch
                        | TextFieldId::NewMixName
                        | TextFieldId::ChannelRename(_)
                        | TextFieldId::MixRename(_)
                        | TextFieldId::BuiltinMixRename(_)
                )
            {
                self.popover = None;
            }
            cx.notify();
            return;
        }
        if key.eq_ignore_ascii_case("enter") {
            match field {
                TextFieldId::ChannelRename(id) => {
                    self.commit_channel_rename(id, cx);
                }
                TextFieldId::MixRename(id) => {
                    if matches!(self.popover, Some((PopoverKind::MixMenu(_), _))) {
                        self.commit_mix_popover_rename(MatrixMixTarget::Custom(id), cx);
                    } else {
                        let name = self.rename_draft.trim().to_owned();
                        self.focused_field = None;
                        if !name.is_empty() {
                            let res = self.service.update_mix(
                                id,
                                CustomMixPatch {
                                    name: Some(name),
                                    ..Default::default()
                                },
                            );
                            self.commit(res, cx);
                        }
                    }
                }
                TextFieldId::BuiltinMixRename(bus) => {
                    let target = match bus {
                        OutputBus::Monitor => MatrixMixTarget::Monitor,
                        OutputBus::Stream => MatrixMixTarget::Stream,
                    };
                    self.commit_mix_popover_rename(target, cx);
                }
                TextFieldId::NewMixName => self.create_mix_from_draft(cx),
                TextFieldId::PadName => self.focus_text_field(TextFieldId::PadPath, cx),
                TextFieldId::PadPath => self.add_wav_pad_from_draft(cx),
                TextFieldId::VstScanPath => self.add_vst_scan_path(cx),
                TextFieldId::SourceSearch | TextFieldId::PluginSearch => {
                    self.focused_field = None;
                }
            }
            cx.notify();
            return;
        }
        if key.eq_ignore_ascii_case("backspace") {
            self.active_text_buf_mut(field).pop();
            cx.notify();
            return;
        }
        if (mods.control || mods.platform) && key.eq_ignore_ascii_case("v") {
            if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                let single_line: String =
                    text.chars().filter(|c| !c.is_control()).take(512).collect();
                self.active_text_buf_mut(field).push_str(&single_line);
                cx.notify();
            }
            return;
        }
        if !mods.control && !mods.alt && !mods.platform {
            if let Some(ch) = event.keystroke.key_char.as_deref() {
                if !ch.is_empty() && !ch.chars().any(char::is_control) {
                    self.active_text_buf_mut(field).push_str(ch);
                    cx.notify();
                }
            }
        }
    }

    pub(crate) fn handle_key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        // 1. Live global hotkey recorder captures the next non-modifier keystroke (Esc cancels).
        if let Some(action) = self.recording_hotkey {
            let key = event.keystroke.key.as_str();
            if key.eq_ignore_ascii_case("escape") {
                self.recording_hotkey = None;
                cx.notify();
                return;
            }
            if let Some(vk) = gpui_key_to_vk(key) {
                let mod_mask = gpui_modifiers_to_hotkey_mask(&event.keystroke.modifiers);
                self.set_hotkey_binding(action, mod_mask, vk, cx);
            }
            return;
        }

        if let Some(field) = self.focused_field {
            self.handle_text_field_key(field, event, cx);
            return;
        }

        // 2. Escape ALWAYS dismisses any active popover, FX sheet, or onboarding modal.
        if event.keystroke.key.eq_ignore_ascii_case("escape") {
            if self.popover.is_some() {
                self.close_popover(cx);
                return;
            }
            if self.help.is_some() {
                self.close_help(cx);
                return;
            }
            if self.fx_sheet.take().is_some() {
                cx.notify();
                return;
            }
            if self.apps_modal_channel.take().is_some() {
                cx.notify();
                return;
            }
            if self.onboarding.is_some() {
                self.skip_onboarding(cx);
                return;
            }
            if self.support_banner_visible {
                self.dismiss_support_banner(SupportPromptAction::Later, cx);
                return;
            }
        }

        let mods = &event.keystroke.modifiers;
        if mods.control || mods.alt || mods.platform {
            return;
        }
        let Some(action) = map_keystroke_to_action(&event.keystroke.key, mods.shift) else {
            return;
        };
        if self.onboarding.is_some() {
            if action == ShortcutAction::Dismiss {
                self.skip_onboarding(cx);
            }
            return;
        }
        if action == ShortcutAction::ToggleHelp {
            self.toggle_help(cx);
            return;
        }
        if self.help.is_some() {
            if action == ShortcutAction::Dismiss {
                self.close_help(cx);
            }
            return;
        }
        if self.fx_sheet.is_some() || self.apps_modal_channel.is_some() || self.popover.is_some() {
            if action == ShortcutAction::Dismiss {
                if self.popover.take().is_none() && self.apps_modal_channel.take().is_none() {
                    self.fx_sheet = None;
                }
                cx.notify();
            }
            return;
        }
        let selected = self.selected_channel;
        match action {
            ShortcutAction::ToggleAudition => {
                let next = match self.state.master.effective_audition_mode() {
                    AuditionMode::Monitor => AuditionMode::Stream,
                    AuditionMode::Stream => AuditionMode::Both,
                    AuditionMode::Both => AuditionMode::Monitor,
                };
                self.set_audition_mode(next, cx);
            }
            ShortcutAction::Dismiss | ShortcutAction::ToggleHelp => {}
            ShortcutAction::SelectAdjacentChannel(step) => {
                let visible: Vec<ChannelId> = self
                    .state
                    .channels
                    .iter()
                    .filter(|c| !c.hidden)
                    .map(|c| c.id)
                    .collect();
                if visible.is_empty() {
                    return;
                }
                let idx = selected
                    .and_then(|id| visible.iter().position(|v| *v == id))
                    .unwrap_or(0) as isize;
                let next = (idx + step).rem_euclid(visible.len() as isize) as usize;
                self.select_channel(visible[next], cx);
            }
            other => {
                let Some(id) = selected else {
                    return;
                };
                match other {
                    ShortcutAction::ToggleSelectedMonitorMute => {
                        if self.channel(id).is_some_and(|c| c.route_to_monitor) {
                            self.toggle_channel_mix_mute(id, MixColumnId::Monitor, cx);
                        } else {
                            self.toggle_channel_mute_all(id, cx);
                        }
                    }
                    ShortcutAction::ToggleSelectedStreamMute => {
                        if self.channel(id).is_some_and(|c| c.route_to_stream) {
                            self.toggle_channel_mix_mute(id, MixColumnId::Stream, cx);
                        } else {
                            self.toggle_channel_mute_all(id, cx);
                        }
                    }
                    ShortcutAction::ToggleSelectedSolo => self.toggle_channel_solo(id, cx),
                    ShortcutAction::ToggleSelectedLink => self.toggle_channel_link(id, cx),
                    ShortcutAction::ToggleSelectedDspBypass => self.toggle_fx_bypass(id, cx),
                    ShortcutAction::AdjustSelectedMonitorGain(delta) => {
                        if self.channel(id).is_some_and(|c| c.route_to_monitor) {
                            self.adjust_channel_gain(id, OutputBus::Monitor, delta, cx);
                        } else {
                            self.channel_master_slider_input(id, SliderInput::Step(delta), cx);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    // --- Titlebar ---

    /// Trigger that opens a popover anchored at the pointer (mouse-down, so it can't double-fire).
    pub(crate) fn popover_opener(
        el: gpui::Stateful<Div>,
        kind: PopoverKind,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        el.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |view, ev: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                view.open_popover(kind.clone(), ev.position, cx);
            }),
        )
    }
}

/// Resolves the Wave Link workspace snapshot to restore when leaving Voicemeeter,
/// trying `workspace_wavelink.json`, backup profiles, and finally `MixerState::default_studio()`.
pub fn resolve_wavelink_restore_snapshot(
    state_path: &Path,
    service: &MixerService,
) -> MixerSnapshot {
    let mut snap = match load_workspace_snapshot(state_path, MixerWorkspace::WaveLink) {
        Ok(Some(snap)) => Some(snap),
        Ok(None) => None,
        Err(err) => {
            warn!("ignoring unreadable Wave Link workspace snapshot: {err}");
            None
        }
    }
    .or_else(
        || match service.find_profile_snapshot("Before Voicemeeter Potato") {
            Ok(found) => found,
            Err(err) => {
                warn!("could not load Before Voicemeeter Potato backup profile: {err}");
                None
            }
        },
    )
    .or_else(
        || match service.find_profile_snapshot("Before Voicemeeter Import") {
            Ok(found) => found,
            Err(err) => {
                warn!("could not load Before Voicemeeter Import backup profile: {err}");
                None
            }
        },
    )
    .unwrap_or_else(|| MixerState::default_studio().to_snapshot());

    snap.master.voicemeeter_mode = false;
    snap.master.dual_output_mirror_audition = true;
    snap.master.audition_custom_mix_id = None;
    snap.master.audition_mode = AuditionMode::Monitor;
    snap.master.monitor_output_mix = OutputBus::Monitor;
    snap
}

/// Resolves the Voicemeeter workspace snapshot to restore, falling back to a fresh
/// `voicemeeter_potato_preset` when `workspace_voicemeeter.json` is absent or unreadable.
pub fn resolve_voicemeeter_restore_snapshot(
    state_path: &Path,
    _service: &MixerService,
    devices: &[AudioDeviceInfo],
) -> MixerSnapshot {
    let mut snap = match load_workspace_snapshot(state_path, MixerWorkspace::Voicemeeter) {
        Ok(Some(snap)) => Some(snap),
        Ok(None) => None,
        Err(err) => {
            warn!("ignoring unreadable Voicemeeter workspace snapshot: {err}");
            None
        }
    }
    .unwrap_or_else(|| MixerState::voicemeeter_potato_preset(devices).to_snapshot());

    snap.master.voicemeeter_mode = true;
    snap.master.dual_output_mirror_audition = false;
    snap
}

/// Picks the initial tab for the `ChannelSource` picker: hardware/blank Aux strips open on
/// Audio Devices, while app/loopback channels open on Running Apps (Isolated).
pub(crate) fn default_source_picker_tab(ch: &ChannelState) -> SourcePickerTab {
    if crate::ui::pages::effects::is_hardware_input_channel(ch)
        || (ch.kind == ChannelKind::Aux && matches!(ch.source, AudioSource::None))
    {
        SourcePickerTab::AudioDevices
    } else {
        SourcePickerTab::RunningApps
    }
}

/// Moves `dragged` directly onto `target`'s index in `items`, shifting intervening elements
/// smoothly (standard drag-and-drop list permutation). Returns `false` if no change occurred.
pub(crate) fn reorder_slice_item<T: PartialEq>(
    items: &mut Vec<T>,
    dragged: &T,
    target: &T,
) -> bool {
    if dragged == target {
        return false;
    }
    let Some(from) = items.iter().position(|x| x == dragged) else {
        return false;
    };
    let Some(to) = items.iter().position(|x| x == target) else {
        return false;
    };
    let item = items.remove(from);
    items.insert(to, item);
    true
}

fn output_devices(devices: &[AudioDeviceInfo]) -> impl Iterator<Item = &AudioDeviceInfo> + Clone {
    devices
        .iter()
        .filter(|d| d.direction == AudioDirection::Output)
}

/// The device My Mix (A1) really renders to: the pinned output while it exists, else the
/// Windows default (mirrors the render engine's `open_primary` fallback).
fn effective_my_mix_output<'a>(
    devices: &'a [AudioDeviceInfo],
    state: &MixerState,
) -> Option<&'a AudioDeviceInfo> {
    let pinned = state.master.monitor.output_device_id.as_deref();
    output_devices(devices)
        .find(|d| Some(d.id.as_str()) == pinned)
        .or_else(|| output_devices(devices).find(|d| d.is_default))
}

/// Same rule as the engine's `choose_system_loopback_strategy`: endpoint loopback (isolated)
/// only when the Windows default output is a different device than My Mix.
pub(crate) fn system_loopback_isolated(devices: &[AudioDeviceInfo], state: &MixerState) -> bool {
    let default = output_devices(devices).find(|d| d.is_default);
    matches!(
        (default, effective_my_mix_output(devices, state)),
        (Some(def), Some(a1)) if def.id != a1.id
    )
}

/// An audible System Audio channel on My Mix while unisolated re-captures every app.
pub(crate) fn system_loopback_echo_risk(devices: &[AudioDeviceInfo], state: &MixerState) -> bool {
    !system_loopback_isolated(devices, state)
        && state.channels.iter().any(|c| {
            c.source == AudioSource::DefaultSystemLoopback && c.route_to_monitor && !c.monitor_muted
        })
}

/// Real speakers/headphones: the default physical output, else the first physical one.
fn pick_physical_output(devices: &[AudioDeviceInfo]) -> Option<&AudioDeviceInfo> {
    let physical = output_devices(devices).filter(|d| classify_virtual_sink(d).is_none());
    physical
        .clone()
        .find(|d| d.is_default)
        .or_else(|| physical.clone().next())
}

/// Where My Mix must be pinned before the Windows default moves to `sink_id`: the current
/// pin when it exists and isn't the sink, else a physical output. `None` = no safe device.
fn my_mix_target_for_isolation(
    devices: &[AudioDeviceInfo],
    state: &MixerState,
    sink_id: &str,
) -> Option<String> {
    let pinned = state.master.monitor.output_device_id.as_deref();
    output_devices(devices)
        .find(|d| Some(d.id.as_str()) == pinned && d.id != sink_id)
        .or_else(|| pick_physical_output(devices).filter(|d| d.id != sink_id))
        .map(|d| d.id.clone())
}

/// Physical output to make the Windows default again: My Mix's pin when physical, else any.
fn physical_restore_target<'a>(
    devices: &'a [AudioDeviceInfo],
    state: &MixerState,
) -> Option<&'a AudioDeviceInfo> {
    let pinned = state.master.monitor.output_device_id.as_deref();
    output_devices(devices)
        .find(|d| Some(d.id.as_str()) == pinned && classify_virtual_sink(d).is_none())
        .or_else(|| pick_physical_output(devices))
}

fn voicemeeter_profile_name_for_path(path: &Path) -> String {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .unwrap_or("");
    if stem.is_empty()
        || stem.eq_ignore_ascii_case("VoiceMeeterBananaDefault")
        || stem.eq_ignore_ascii_case("VoiceMeeterDefault")
        || stem.eq_ignore_ascii_case("VoiceMeeterPotatoDefault")
    {
        "Voicemeeter Import".to_owned()
    } else {
        stem.to_owned()
    }
}

fn open_path_in_shell(dir: &Path, label: &str, view: &mut MixerView, cx: &mut Context<MixerView>) {
    let opener = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    if let Err(err) = Command::new(opener).arg(dir).spawn() {
        view.push_toast(
            format!("Couldn't open the {label}: {err}"),
            ToastKind::Error,
            cx,
        );
    }
}

enum BackupImportOrigin {
    File(PathBuf),
    Folder(PathBuf, String),
}

async fn recv_optional_settings(
    rx: &mut Option<tokio::sync::mpsc::UnboundedReceiver<UserSettings>>,
) -> Option<UserSettings> {
    match rx.as_mut() {
        Some(channel) => channel.recv().await,
        None => None,
    }
}

fn default_backup_export_dir() -> PathBuf {
    if let Some(profile) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
        let profile_dir = PathBuf::from(profile);
        let docs = profile_dir.join("Documents");
        if docs.is_dir() {
            return docs;
        }
        if profile_dir.is_dir() {
            return profile_dir;
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn folder_source_label(dir: &Path) -> String {
    let name = dir
        .file_name()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .unwrap_or("");
    if name.eq_ignore_ascii_case("AudLink") || name.eq_ignore_ascii_case(".audlink-data") {
        "AudLink".to_owned()
    } else if name.eq_ignore_ascii_case("Audiorist") || name.eq_ignore_ascii_case(".audiorist-data")
    {
        "Audiorist".to_owned()
    } else if name.eq_ignore_ascii_case("AudTato") || name.eq_ignore_ascii_case(".audtato-data") {
        "AudTato Folder".to_owned()
    } else if name.is_empty() {
        "Legacy Folder".to_owned()
    } else {
        name.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scroll_axis_clamps_within_bounds_and_handles_non_finite_values() {
        assert_eq!(clamp_scroll_axis(0.0, -120.0, 500.0), -120.0);
        assert_eq!(clamp_scroll_axis(-450.0, -200.0, 500.0), -500.0);
        assert_eq!(clamp_scroll_axis(-50.0, 200.0, 500.0), 0.0);
        assert_eq!(clamp_scroll_axis(-50.0, -50.0, 0.0), 0.0);
        assert_eq!(clamp_scroll_axis(f32::NAN, -10.0, 500.0), 0.0);
    }

    #[test]
    fn gpui_modifiers_map_to_win32_hotkey_bits() {
        let mut mods = gpui::Modifiers::default();
        assert_eq!(gpui_modifiers_to_hotkey_mask(&mods), 0);
        mods.control = true;
        mods.shift = true;
        assert_eq!(
            gpui_modifiers_to_hotkey_mask(&mods),
            HOTKEY_MOD_CTRL | HOTKEY_MOD_SHIFT
        );
        mods.alt = true;
        mods.platform = true;
        assert_eq!(
            gpui_modifiers_to_hotkey_mask(&mods),
            HOTKEY_MOD_ALT | HOTKEY_MOD_CTRL | HOTKEY_MOD_SHIFT | HOTKEY_MOD_WIN
        );
    }

    #[test]
    fn sidebar_auto_collapses_below_1360_and_honors_manual_override() {
        // Auto mode (`None`): collapsed under 1360px, expanded at >= 1360px.
        assert!(effective_sidebar_collapsed(None, 1280.0));
        assert!(effective_sidebar_collapsed(None, 1359.5));
        assert!(!effective_sidebar_collapsed(None, 1360.0));
        assert!(!effective_sidebar_collapsed(None, 1920.0));
        assert_eq!(effective_sidebar_width(None, 1280.0), SIDEBAR_COLLAPSED_PX);
        assert_eq!(effective_sidebar_width(None, 1920.0), SIDEBAR_WIDTH_PX);

        // Manual override always wins regardless of viewport width.
        assert!(!effective_sidebar_collapsed(Some(false), 1280.0));
        assert_eq!(
            effective_sidebar_width(Some(false), 1280.0),
            SIDEBAR_WIDTH_PX
        );
        assert!(effective_sidebar_collapsed(Some(true), 1920.0));
        assert_eq!(
            effective_sidebar_width(Some(true), 1920.0),
            SIDEBAR_COLLAPSED_PX
        );

        // Non-finite width safely defaults to collapsed.
        assert!(effective_sidebar_collapsed(None, f32::NAN));
    }

    fn out(id: &str, name: &str, is_default: bool) -> AudioDeviceInfo {
        AudioDeviceInfo {
            id: id.to_owned(),
            name: name.to_owned(),
            direction: AudioDirection::Output,
            is_default,
            is_elgato_virtual: false,
            sample_rate: 48_000,
            channels: 2,
        }
    }

    fn pin_my_mix(state: &mut MixerState, id: Option<&str>) {
        state.master.monitor.output_device_id = id.map(str::to_owned);
    }

    #[test]
    fn system_loopback_isolation_follows_default_vs_effective_my_mix() {
        let mut state = MixerState::default_studio();
        let mut devices = vec![
            out("hp", "Headphones (Realtek)", true),
            out("sys", "System (AudTato Virtual Audio)", false),
        ];
        // Unpinned My Mix follows the default: same endpoint, so not isolated.
        assert!(!system_loopback_isolated(&devices, &state));
        // Pinned to the default device: still the same endpoint.
        pin_my_mix(&mut state, Some("hp"));
        assert!(!system_loopback_isolated(&devices, &state));
        // Default moved to the virtual sink while My Mix stays on headphones: isolated.
        devices[0].is_default = false;
        devices[1].is_default = true;
        assert!(system_loopback_isolated(&devices, &state));
        // A stale pin falls back to the default like the engine does: not isolated.
        pin_my_mix(&mut state, Some("unplugged"));
        assert!(!system_loopback_isolated(&devices, &state));
    }

    #[test]
    fn echo_risk_needs_an_audible_system_channel_on_my_mix_while_unisolated() {
        let mut state = MixerState::default_studio();
        let devices = vec![out("hp", "Headphones", true)];
        let sys = state
            .channels
            .iter()
            .position(|c| c.source == AudioSource::DefaultSystemLoopback)
            .expect("studio has a System channel");
        state.channels[sys].route_to_monitor = false;
        assert!(!system_loopback_echo_risk(&devices, &state));
        state.channels[sys].route_to_monitor = true;
        assert!(system_loopback_echo_risk(&devices, &state));
        state.channels[sys].monitor_muted = true;
        assert!(!system_loopback_echo_risk(&devices, &state));
    }

    #[test]
    fn isolation_pins_my_mix_to_a_physical_output_and_never_to_the_sink() {
        let mut state = MixerState::default_studio();
        let devices = vec![
            out("vm", "Voicemeeter Input (VB-Audio Voicemeeter VAIO)", false),
            out("spk", "Speakers (Realtek)", true),
            out("sys", "System (AudTato Virtual Audio)", false),
        ];
        // Unpinned: pick the default physical output.
        assert_eq!(
            my_mix_target_for_isolation(&devices, &state, "sys").as_deref(),
            Some("spk")
        );
        // A deliberate pin elsewhere is kept.
        pin_my_mix(&mut state, Some("vm"));
        assert_eq!(
            my_mix_target_for_isolation(&devices, &state, "sys").as_deref(),
            Some("vm")
        );
        // Pinned to the sink itself would loop: fall back to physical.
        pin_my_mix(&mut state, Some("sys"));
        assert_eq!(
            my_mix_target_for_isolation(&devices, &state, "sys").as_deref(),
            Some("spk")
        );
        // Only virtual sinks present: refuse.
        let virtual_only = vec![out("sys", "System (AudTato Virtual Audio)", true)];
        pin_my_mix(&mut state, None);
        assert_eq!(
            my_mix_target_for_isolation(&virtual_only, &state, "sys"),
            None
        );
    }

    #[test]
    fn restore_prefers_physical_my_mix_pin_then_any_physical_output() {
        let mut state = MixerState::default_studio();
        let devices = vec![
            out("sys", "System (AudTato Virtual Audio)", true),
            out("spk", "Speakers (Realtek)", false),
            out("hp", "Headphones (USB)", false),
        ];
        assert_eq!(
            physical_restore_target(&devices, &state).map(|d| d.id.as_str()),
            Some("spk")
        );
        pin_my_mix(&mut state, Some("hp"));
        assert_eq!(
            physical_restore_target(&devices, &state).map(|d| d.id.as_str()),
            Some("hp")
        );
        pin_my_mix(&mut state, Some("sys"));
        assert_eq!(
            physical_restore_target(&devices, &state).map(|d| d.id.as_str()),
            Some("spk")
        );
    }

    #[test]
    fn reorder_slice_item_moves_forward_backward_and_ignores_noops() {
        let mut items = vec![1, 2, 3, 4];
        assert!(!reorder_slice_item(&mut items, &2, &2));
        assert!(!reorder_slice_item(&mut items, &9, &2));
        assert!(!reorder_slice_item(&mut items, &2, &9));
        assert_eq!(items, vec![1, 2, 3, 4]);

        // Dragging first item onto third shifts 2 and 3 left.
        assert!(reorder_slice_item(&mut items, &1, &3));
        assert_eq!(items, vec![2, 3, 1, 4]);

        // Dragging last item onto first shifts everything right.
        assert!(reorder_slice_item(&mut items, &4, &2));
        assert_eq!(items, vec![4, 2, 3, 1]);
    }

    fn make_test_service(initial: MixerState) -> MixerService {
        MixerService::new(
            initial,
            Arc::new(crate::audio::MockAudioBackend::new()),
            Arc::new(crate::storage::InMemoryProfileRepository::new()),
        )
        .expect("service starts")
    }

    #[test]
    fn resolve_wavelink_snapshot_prefers_workspace_then_backups_and_enforces_master() {
        let dir = tempfile::tempdir().unwrap();
        let state_path = dir.path().join("state.json");

        // 1. Default studio fallback when neither workspace file nor backup profile exists.
        let svc = make_test_service(MixerState::default_studio());
        let fallback = resolve_wavelink_restore_snapshot(&state_path, &svc);
        assert!(!fallback.master.voicemeeter_mode);
        assert!(fallback.master.dual_output_mirror_audition);
        assert_eq!(fallback.master.audition_custom_mix_id, None);
        assert_eq!(fallback.master.audition_mode, AuditionMode::Monitor);
        assert_eq!(fallback.master.monitor_output_mix, OutputBus::Monitor);

        // 2. Falls back to "Before Voicemeeter Import" if "Before Voicemeeter Potato" is absent.
        let mut before_import = MixerState::default_studio();
        before_import.channels[0].monitor_gain_db = -8.0;
        svc.replace_mixer_snapshot(before_import.to_snapshot(), None)
            .unwrap();
        svc.save_profile("Before Voicemeeter Import").unwrap();
        assert_eq!(
            resolve_wavelink_restore_snapshot(&state_path, &svc).channels[0].monitor_gain_db,
            -8.0
        );

        // 3. Prefers "Before Voicemeeter Potato" over "Before Voicemeeter Import".
        let mut before_potato = MixerState::default_studio();
        before_potato.channels[0].monitor_gain_db = -4.5;
        svc.replace_mixer_snapshot(before_potato.to_snapshot(), None)
            .unwrap();
        svc.save_profile("Before Voicemeeter Potato").unwrap();
        assert_eq!(
            resolve_wavelink_restore_snapshot(&state_path, &svc).channels[0].monitor_gain_db,
            -4.5
        );

        // 4. Prefers `workspace_wavelink.json` over backup profiles and normalizes dirty master flags.
        let mut saved_wl = MixerState::default_studio();
        saved_wl.channels[0].monitor_gain_db = -2.25;
        saved_wl.master.voicemeeter_mode = true;
        saved_wl.master.dual_output_mirror_audition = false;
        saved_wl.master.audition_mode = AuditionMode::Stream;
        saved_wl.master.monitor_output_mix = OutputBus::Stream;
        saved_wl.master.audition_custom_mix_id = Some(Uuid::new_v4());
        save_workspace_snapshot(
            &state_path,
            MixerWorkspace::WaveLink,
            &saved_wl.to_snapshot(),
        )
        .unwrap();

        let resolved = resolve_wavelink_restore_snapshot(&state_path, &svc);
        assert_eq!(resolved.channels[0].monitor_gain_db, -2.25);
        assert!(!resolved.master.voicemeeter_mode);
        assert!(resolved.master.dual_output_mirror_audition);
        assert_eq!(resolved.master.audition_custom_mix_id, None);
        assert_eq!(resolved.master.audition_mode, AuditionMode::Monitor);
        assert_eq!(resolved.master.monitor_output_mix, OutputBus::Monitor);

        // 5. Corrupt workspace file falls back cleanly to backup profile instead of panicking.
        std::fs::write(
            crate::system::state_store::workspace_state_path(&state_path, MixerWorkspace::WaveLink),
            b"{corrupt",
        )
        .unwrap();
        assert_eq!(
            resolve_wavelink_restore_snapshot(&state_path, &svc).channels[0].monitor_gain_db,
            -4.5
        );
    }

    #[test]
    fn resolve_voicemeeter_snapshot_restores_saved_or_potato_preset_without_bleed() {
        let dir = tempfile::tempdir().unwrap();
        let state_path = dir.path().join("state.json");
        let svc = make_test_service(MixerState::default_studio());

        // Missing file -> fresh Potato preset with Voicemeeter master invariants.
        let fresh = resolve_voicemeeter_restore_snapshot(&state_path, &svc, &[]);
        assert!(fresh.master.voicemeeter_mode);
        assert!(!fresh.master.dual_output_mirror_audition);
        assert!(fresh.channels.iter().any(|c| c.name == "VAIO · System"));

        // Saved Voicemeeter snapshot wins and enforces master flags.
        let mut custom_vm = MixerState::voicemeeter_potato_preset(&[]);
        custom_vm.channels[0].monitor_gain_db = -6.5;
        custom_vm.master.voicemeeter_mode = false;
        custom_vm.master.dual_output_mirror_audition = true;
        save_workspace_snapshot(
            &state_path,
            MixerWorkspace::Voicemeeter,
            &custom_vm.to_snapshot(),
        )
        .unwrap();

        let restored = resolve_voicemeeter_restore_snapshot(&state_path, &svc, &[]);
        assert_eq!(restored.channels[0].monitor_gain_db, -6.5);
        assert!(restored.master.voicemeeter_mode);
        assert!(!restored.master.dual_output_mirror_audition);

        // Corrupt Voicemeeter snapshot falls back cleanly to Potato preset.
        std::fs::write(
            crate::system::state_store::workspace_state_path(
                &state_path,
                MixerWorkspace::Voicemeeter,
            ),
            b"{corrupt",
        )
        .unwrap();
        let healed = resolve_voicemeeter_restore_snapshot(&state_path, &svc, &[]);
        assert!(healed.master.voicemeeter_mode);
        assert!(!healed.master.dual_output_mirror_audition);
    }

    #[test]
    fn workspace_roundtrip_wavelink_potato_wavelink_potato_has_zero_bleed() {
        let dir = tempfile::tempdir().unwrap();
        let state_path = dir.path().join("state.json");

        // 1. Start in Wave Link workspace with custom Aux channel & gain edit.
        let svc = make_test_service(MixerState::default_studio());
        let spotify = svc
            .create_channel(ChannelConfig {
                name: "Spotify".into(),
                kind: ChannelKind::Aux,
                input_device_id: None,
                color_accent: None,
                source: Some(AudioSource::Application {
                    process_name: "Spotify.exe".into(),
                    pid: None,
                    isolated_device_id: None,
                    isolated_device_name: None,
                }),
            })
            .unwrap();
        svc.set_channel_gain(spotify.id, OutputBus::Monitor, -5.5)
            .unwrap();
        save_workspace_snapshot(
            &state_path,
            MixerWorkspace::WaveLink,
            &svc.state_snapshot().to_snapshot(),
        )
        .unwrap();

        // 2. Switch to Potato workspace for the first time & mutate Potato state.
        let potato = svc.apply_voicemeeter_potato_preset().unwrap();
        assert!(potato.master.voicemeeter_mode);
        assert!(!potato.master.dual_output_mirror_audition);
        assert!(!potato.channels.iter().any(|c| c.name == "Spotify"));
        let mic1_id = potato
            .channels
            .iter()
            .find(|c| c.name == "Mic 1")
            .expect("Potato Mic 1")
            .id;
        svc.set_channel_gain(mic1_id, OutputBus::Monitor, -3.5)
            .unwrap();
        svc.set_audition_mode(AuditionMode::Stream).unwrap();
        let vm_mix_count = svc.state_snapshot().custom_mixes.len();
        assert!(vm_mix_count >= 5);
        save_workspace_snapshot(
            &state_path,
            MixerWorkspace::Voicemeeter,
            &svc.state_snapshot().to_snapshot(),
        )
        .unwrap();

        // 3. Switch back to Wave Link: zero Potato strips, custom mixes, or audition bleed.
        let wl_snap = resolve_wavelink_restore_snapshot(&state_path, &svc);
        let wl_live = svc.replace_mixer_snapshot(wl_snap, None).unwrap();
        assert!(!wl_live.master.voicemeeter_mode);
        assert!(wl_live.master.dual_output_mirror_audition);
        assert_eq!(wl_live.master.audition_mode, AuditionMode::Monitor);
        assert_eq!(wl_live.master.audition_custom_mix_id, None);
        assert_eq!(wl_live.custom_mixes.len(), 0);
        assert!(!wl_live.channels.iter().any(|c| c.name == "VAIO · System"));
        let restored_spotify = wl_live
            .channels
            .iter()
            .find(|c| c.name == "Spotify")
            .expect("Wave Link Spotify kept");
        assert_eq!(restored_spotify.monitor_gain_db, -5.5);

        // 4. Switch back to Potato: saved Potato edit survives with zero Wave Link bleed.
        let vm_snap = resolve_voicemeeter_restore_snapshot(&state_path, &svc, &[]);
        let vm_live = svc
            .replace_mixer_snapshot(vm_snap, Some("Voicemeeter Potato".to_owned()))
            .unwrap();
        assert!(vm_live.master.voicemeeter_mode);
        assert!(!vm_live.master.dual_output_mirror_audition);
        assert_eq!(vm_live.master.audition_mode, AuditionMode::Stream);
        assert_eq!(vm_live.custom_mixes.len(), vm_mix_count);
        assert!(!vm_live.channels.iter().any(|c| c.name == "Spotify"));
        assert_eq!(
            vm_live
                .channels
                .iter()
                .find(|c| c.name == "Mic 1")
                .unwrap()
                .monitor_gain_db,
            -3.5
        );
    }

    #[test]
    fn source_picker_tab_defaults_by_channel_role() {
        let ch = |kind, source| {
            ChannelState::from_config(
                ChannelConfig {
                    name: "Strip".into(),
                    kind,
                    input_device_id: None,
                    color_accent: None,
                    source: Some(source),
                },
                0,
            )
        };

        assert_eq!(
            default_source_picker_tab(&ch(ChannelKind::Mic, AudioSource::DefaultInput)),
            SourcePickerTab::AudioDevices
        );
        assert_eq!(
            default_source_picker_tab(&ch(
                ChannelKind::Aux,
                AudioSource::InputDevice {
                    device_id: "line-in".into()
                }
            )),
            SourcePickerTab::AudioDevices
        );
        assert_eq!(
            default_source_picker_tab(&ch(ChannelKind::Aux, AudioSource::None)),
            SourcePickerTab::AudioDevices
        );
        assert_eq!(
            default_source_picker_tab(&ch(
                ChannelKind::Aux,
                AudioSource::Application {
                    process_name: "Discord.exe".into(),
                    pid: None,
                    isolated_device_id: None,
                    isolated_device_name: None,
                }
            )),
            SourcePickerTab::RunningApps
        );
        assert_eq!(
            default_source_picker_tab(&ch(ChannelKind::Game, AudioSource::None)),
            SourcePickerTab::RunningApps
        );
        assert_eq!(
            default_source_picker_tab(&ch(ChannelKind::System, AudioSource::DefaultSystemLoopback)),
            SourcePickerTab::RunningApps
        );
    }

    fn test_session(
        endpoint_id: &str,
        pid: u32,
        process_name: &str,
        volume: f32,
        muted: bool,
    ) -> EndpointAppSession {
        EndpointAppSession {
            endpoint_id: endpoint_id.to_owned(),
            pid,
            process_name: process_name.to_owned(),
            display_name: process_name.trim_end_matches(".exe").to_owned(),
            volume,
            muted,
            active: true,
        }
    }

    #[test]
    fn potato_session_poll_gate_runs_only_for_visible_vertical_potato_mixer() {
        assert!(should_poll_potato_sessions(
            true,
            NavPage::Mixer,
            false,
            false,
            MixerLayout::Vertical,
        ));
        assert!(!should_poll_potato_sessions(
            false,
            NavPage::Mixer,
            false,
            false,
            MixerLayout::Vertical,
        ));
        assert!(!should_poll_potato_sessions(
            true,
            NavPage::Routing,
            false,
            false,
            MixerLayout::Vertical,
        ));
        assert!(!should_poll_potato_sessions(
            true,
            NavPage::Mixer,
            true,
            false,
            MixerLayout::Vertical,
        ));
        assert!(!should_poll_potato_sessions(
            true,
            NavPage::Mixer,
            false,
            true,
            MixerLayout::Vertical,
        ));
        assert!(!should_poll_potato_sessions(
            true,
            NavPage::Mixer,
            false,
            false,
            MixerLayout::Matrix,
        ));
        assert!(!should_poll_potato_sessions(
            true,
            NavPage::Mixer,
            false,
            false,
            MixerLayout::Horizontal,
        ));
    }

    #[test]
    fn optimistic_session_volume_and_mute_match_endpoint_and_stem() {
        let mut sessions = vec![
            test_session("vaio-1", 101, "Spotify.exe", 0.8, false),
            test_session("vaio-1", 202, "spotify.exe", 0.6, false),
            test_session("vaio-2", 303, "Spotify.exe", 0.5, false),
        ];

        assert!(apply_optimistic_session_volume(
            &mut sessions,
            "vaio-1",
            "spotify",
            1.4
        ));
        assert_eq!(sessions[0].volume, 1.0);
        assert_eq!(sessions[1].volume, 1.0);
        assert_eq!(sessions[2].volume, 0.5);

        assert!(!apply_optimistic_session_volume(
            &mut sessions,
            "vaio-1",
            "Spotify.exe",
            f32::NAN
        ));
        assert!(!apply_optimistic_session_volume(
            &mut sessions,
            "missing",
            "Spotify.exe",
            0.25
        ));
        assert_eq!(sessions[0].volume, 1.0);

        assert_eq!(
            toggle_optimistic_session_mute(&mut sessions, "vaio-1", "SPOTIFY.EXE"),
            Some(true)
        );
        assert!(sessions[0].muted);
        assert!(sessions[1].muted);
        assert!(!sessions[2].muted);

        assert_eq!(
            toggle_optimistic_session_mute(&mut sessions, "vaio-1", "SPOTIFY.EXE"),
            Some(false)
        );
        assert!(!sessions[0].muted);
        assert!(!sessions[1].muted);
        assert_eq!(
            toggle_optimistic_session_mute(&mut sessions, "vaio-1", "discord.exe"),
            None
        );
    }

    #[test]
    fn folder_source_label_normalizes_legacy_app_folders() {
        assert_eq!(
            folder_source_label(Path::new(r"C:\Users\Test\AppData\Local\AudLink")),
            "AudLink"
        );
        assert_eq!(folder_source_label(Path::new(".audlink-data")), "AudLink");
        assert_eq!(
            folder_source_label(Path::new(r"C:\Users\Test\AppData\Local\Audiorist")),
            "Audiorist"
        );
        assert_eq!(
            folder_source_label(Path::new(".audiorist-data")),
            "Audiorist"
        );
        assert_eq!(folder_source_label(Path::new(r"D:\Backups\MyMix")), "MyMix");
    }
}
