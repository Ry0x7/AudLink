//! Root studio console (`MixerView`): state + actions, event-driven service bridge (zero idle
//! polling), unified Apple-Pro frameless titlebar, collapsible Sequoia sidebar, 6 studio pages,
//! Mini Mode switching, background plugin/app discovery, and `UserSettings` persistence.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    div, ease_out_quint, point, prelude::*, px, size, Animation, AnimationExt, Context, Div,
    ElementId, FocusHandle, FontWeight, Hsla, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, Pixels, Point, Render, ScrollEvent, ScrollHandle, SharedString, Task, Window,
    WindowControlArea,
};
use tokio::sync::broadcast::error::RecvError;
use tracing::warn;
use uuid::Uuid;

use crate::audio::soundboard::delete_recording as delete_recording_file;
use crate::audio::{list_recordings, DEFAULT_RECORDINGS_DIR};
use crate::config::AppConfig;
use crate::domain::models::{
    AudioAppInfo, AudioDeviceInfo, AudioDirection, AudioEngineConfig, AudioEngineStatus,
    AudioSource, AuditionMode, BananaBus, BusPatch, ChannelConfig, ChannelId, ChannelKind,
    ChannelPatch, ChannelState, CustomMixPatch, DspChainConfig, DualOutputMode, InputChannelMode,
    IntellipanConfig, MeterReading, MeterSnapshot, MixId, MixKind, MixerEvent, MixerState,
    OutputBus, PluginDescriptor, ProfileSummary, RecorderStatus, RecordingFileInfo, SoundPad,
    SpatialConfig, SpatialPreset, VoicePreset, MAX_GAIN_DB, MIN_GAIN_DB,
};
use crate::domain::ports::AudioBackend;
use crate::domain::service::MixerService;
use crate::plugins::scan_plugins;
use crate::system::hotkeys::{format_hotkey_label, gpui_key_to_vk, GlobalHotkeyManager};
use crate::system::settings::{
    default_keybinds, default_settings_path, save_settings, AccentColor, HotkeyAction,
    KeybindEntry, ThemeId, UserSettings, HOTKEY_MOD_ALT, HOTKEY_MOD_CTRL, HOTKEY_MOD_SHIFT,
    HOTKEY_MOD_WIN,
};
use crate::system::startup::set_startup_enabled;
use crate::system::updater::ReleaseInfo;
use crate::ui::app_logo::{
    clear_negative_process_cache, render_image_for_process, snapshot_window_titles,
};
use crate::ui::controls::{button, icon_button, segmented, SliderInput, TextFieldId, ViewAction};
use crate::ui::effects_page::PluginFormatFilter;
use crate::ui::fx_sheet::FxTab;
use crate::ui::help_overlay::HelpTab;
use crate::ui::icons::{
    brand_mark, icon, ARROW_DOWN, AUDIOPHILE_WAVE, CHEVRON_LEFT, CHEVRON_RIGHT, EYE, HELP_CIRCLE,
    LAYOUT_HORIZONTAL, LAYOUT_VERTICAL, MINI_WINDOW, MOON, PLUS, SUN, WIN_CLOSE, WIN_MAX, WIN_MIN,
    WIN_RESTORE,
};
use crate::ui::onboarding::OnboardingState;
use crate::ui::overlays::{AddChannelTab, PopoverKind, SourcePickerTab, Toast, ToastKind};
use crate::ui::theme::{
    alpha, channel_kind_label, map_keystroke_to_action, prefs_path, ratio_to_gain_db, unique_name,
    Appearance, NavPage, Palette, ShortcutAction, UiMode, UiPrefs, FULL_WINDOW_HEIGHT_PX,
    FULL_WINDOW_WIDTH_PX, MINI_WINDOW_HEIGHT_PX, MINI_WINDOW_WIDTH_PX, RADIUS_CONTROL, RADIUS_PILL,
    TITLEBAR_HEIGHT_PX,
};
use crate::ui::{next_audition_mode, next_dual_output_mode};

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

pub struct MixerView {
    pub(crate) service: Arc<MixerService>,
    pub(crate) audio: Arc<dyn AudioBackend>,
    pub(crate) config: AppConfig,
    pub(crate) state: MixerState,
    pub(crate) devices: Vec<AudioDeviceInfo>,
    pub(crate) profiles: Vec<ProfileSummary>,
    pub(crate) meters: MeterSnapshot,
    pub(crate) engine_status: AudioEngineStatus,
    pub(crate) selected_channel: Option<ChannelId>,
    pub(crate) prefs: UiPrefs,
    pub(crate) settings: UserSettings,
    settings_path: PathBuf,
    tray_available: bool,
    close_to_tray_flag: Rc<Cell<bool>>,
    hotkeys: Option<Arc<GlobalHotkeyManager>>,
    pub(crate) recording_hotkey: Option<HotkeyAction>,

    // Dedicated scroll handles for horizontal channel deck & isolated modals/lists
    pub(crate) channel_deck_scroll: ScrollHandle,
    pub(crate) popover_scroll: ScrollHandle,
    pub(crate) wizard_scroll: ScrollHandle,
    pub(crate) fx_sheet_scroll: ScrollHandle,
    pub(crate) plugin_catalog_scroll: ScrollHandle,
    pub(crate) help_scroll: ScrollHandle,

    // Navigation, Mini Mode & finite transition nonces
    pub(crate) active_page: NavPage,
    pub(crate) sidebar_collapsed: bool,
    pub(crate) mini_mode: bool,
    pub(crate) page_nonce: u64,
    pub(crate) popover_nonce: u64,
    pub(crate) sheet_nonce: u64,

    // Overlays & modals
    pub(crate) popover: Option<(PopoverKind, Point<Pixels>)>,
    pub(crate) fx_sheet: Option<(ChannelId, FxTab)>,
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
    pub(crate) window_titles: HashMap<u32, String>,
    pub(crate) loading_apps: bool,
    pub(crate) apps_nonce: u64,

    // Recorder & library
    pub(crate) recorder: RecorderStatus,
    pub(crate) record_source: OutputBus,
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
    pub(crate) scanning_plugins: bool,
    pub(crate) scan_nonce: u64,
    plugin_auto_scanned: bool,

    // Routing & Settings drafts
    pub(crate) new_mix_name_draft: String,
    pub(crate) new_mix_kind: MixKind,
    pub(crate) draft_sample_rate: u32,
    pub(crate) draft_buffer_frames: u32,
    pub(crate) draft_exclusive_mode: bool,
    pub(crate) vst_path_draft: String,

    // Single-line text input state
    pub(crate) focused_field: Option<TextFieldId>,
    pub(crate) source_search: String,
    pub(crate) plugin_search: String,
    pub(crate) rename_draft: String,

    pub(crate) update_status: UpdateStatus,
    next_toast_id: u64,
    focus_handle: FocusHandle,
    _event_task: Task<()>,
    _rec_task: Option<Task<()>>,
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
        hotkeys: Option<Arc<GlobalHotkeyManager>>,
        startup_error: Option<String>,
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

        let prefs = UiPrefs {
            appearance: if settings.effective_theme().is_dark() {
                Appearance::Dark
            } else {
                Appearance::Light
            },
            ui_mode: if settings.pro_mode {
                UiMode::Pro
            } else {
                UiMode::Simple
            },
        };
        close_to_tray_flag.set(settings.close_to_tray);

        let show_onboarding = !settings.onboarding_completed;
        let onboarding = show_onboarding
            .then(|| OnboardingState::new(&devices, &state, prefs.ui_mode, &settings));

        let rec_dir = if !recorder.recordings_dir.trim().is_empty() {
            PathBuf::from(&recorder.recordings_dir)
        } else {
            PathBuf::from(DEFAULT_RECORDINGS_DIR)
        };
        let recordings = list_recordings(&rec_dir);

        // Single zero-idle-poll listener awaiting domain broadcasts and active meter updates.
        let mut event_rx = service.subscribe_events();
        let mut meter_rx = service.subscribe_meters();
        let event_task = cx.spawn(async move |this, cx| {
            let mut events_open = true;
            let mut meters_open = true;
            while events_open || meters_open {
                tokio::select! {
                    ev = event_rx.recv(), if events_open => {
                        let alive = match ev {
                            Ok(event) => this.update(cx, |view, cx| {
                                view.apply_event(event);
                                cx.notify();
                            }).is_ok(),
                            Err(RecvError::Lagged(_)) => this.update(cx, |view, cx| {
                                view.refresh_all();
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
                    changed = meter_rx.changed(), if meters_open => {
                        if changed.is_err() {
                            meters_open = false;
                            continue;
                        }
                        let snapshot = meter_rx.borrow_and_update().clone();
                        let alive = this.update(cx, |view, cx| {
                            view.meters = snapshot;
                            if view.shows_meters() {
                                cx.notify();
                            }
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
        let mini_mode = settings.mini_mode;

        let mut view = Self {
            service,
            audio,
            config,
            state,
            devices,
            profiles,
            meters,
            engine_status,
            selected_channel,
            prefs,
            settings,
            settings_path: default_settings_path(),
            tray_available,
            close_to_tray_flag,
            hotkeys,
            recording_hotkey: None,
            channel_deck_scroll: ScrollHandle::new(),
            popover_scroll: ScrollHandle::new(),
            wizard_scroll: ScrollHandle::new(),
            fx_sheet_scroll: ScrollHandle::new(),
            plugin_catalog_scroll: ScrollHandle::new(),
            help_scroll: ScrollHandle::new(),
            active_page: NavPage::Mixer,
            sidebar_collapsed: false,
            mini_mode,
            page_nonce: 0,
            popover_nonce: 0,
            sheet_nonce: 0,
            popover: None,
            fx_sheet: None,
            onboarding,
            help: None,
            last_dark_theme: None,
            toasts: Vec::new(),
            source_picker_tab: SourcePickerTab::RunningApps,
            add_channel_tab: AddChannelTab::RunningApp,
            audio_apps: Vec::new(),
            window_titles: HashMap::new(),
            loading_apps: false,
            apps_nonce: 0,
            record_source: recorder.source_bus,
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
            scanning_plugins: false,
            scan_nonce: 0,
            plugin_auto_scanned: false,
            new_mix_name_draft: String::new(),
            new_mix_kind: MixKind::Hardware,
            draft_sample_rate,
            draft_buffer_frames,
            draft_exclusive_mode,
            vst_path_draft: String::new(),
            focused_field: None,
            source_search: String::new(),
            plugin_search: String::new(),
            rename_draft: String::new(),
            update_status: UpdateStatus::Idle,
            next_toast_id: 0,
            focus_handle: cx.focus_handle(),
            _event_task: event_task,
            _rec_task: None,
        };
        if let Some(err) = startup_error.or(device_err) {
            view.push_toast(err, ToastKind::Error, cx);
        }
        if view.recorder.is_recording {
            view.sync_recorder_timer(cx);
        }
        if view.settings.auto_update {
            view.check_for_updates(cx);
        }
        view
    }

    pub fn focus_handle(&self) -> FocusHandle {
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

    pub(crate) fn is_voicemeeter(&self) -> bool {
        self.settings.voicemeeter_mode
    }

    /// True when Dual Physical Output (Headset/IEM + Speakers) is active and A2 has a distinct output device.
    pub(crate) fn has_secondary_speakers(&self) -> bool {
        if self.settings.voicemeeter_mode || !self.state.master.dual_output_mirror_audition {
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
        let default_out = self
            .devices
            .iter()
            .find(|d| d.direction == AudioDirection::Output && d.is_default)
            .map(|d| d.id.as_str());
        let a1_id = self
            .state
            .master
            .monitor
            .output_device_id
            .as_deref()
            .filter(|s| !s.is_empty())
            .or(default_out);
        a1_id != Some(a2_id)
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

    /// Keeps `service.set_selected_spectrum_channel` synced strictly while viewing Effects & Plugins.
    pub(crate) fn sync_selected_spectrum_channel(&mut self) {
        let want = if !self.mini_mode && self.active_page == NavPage::Effects {
            self.active_effects_channel().map(|c| c.id)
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
        cx.notify();
    }

    // --- Navigation, Mini Mode & Window Controls ---

    pub(crate) fn navigate(&mut self, page: NavPage, cx: &mut Context<Self>) {
        if self.active_page != page {
            self.active_page = page;
            self.page_nonce = self.page_nonce.wrapping_add(1);
            self.popover = None;
            self.focused_field = None;
            self.recording_hotkey = None;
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
            cx.notify();
        }
    }

    pub(crate) fn open_effects_for_channel(&mut self, id: ChannelId, cx: &mut Context<Self>) {
        self.selected_channel = Some(id);
        self.effects_channel = Some(id);
        self.navigate(NavPage::Effects, cx);
        self.sync_selected_spectrum_channel();
    }

    pub(crate) fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_collapsed = !self.sidebar_collapsed;
        cx.notify();
    }

    pub(crate) fn toggle_mini_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.mini_mode = !self.mini_mode;
        self.popover = None;
        self.fx_sheet = None;
        self.focused_field = None;
        self.settings.mini_mode = self.mini_mode;
        self.save_user_settings();
        self.sync_selected_spectrum_channel();

        let target = if self.mini_mode {
            size(px(MINI_WINDOW_WIDTH_PX), px(MINI_WINDOW_HEIGHT_PX))
        } else {
            size(px(FULL_WINDOW_WIDTH_PX), px(FULL_WINDOW_HEIGHT_PX))
        };
        window.resize(target);
        cx.notify();
    }

    pub(crate) fn handle_minimize(&mut self, window: &mut Window, _cx: &mut Context<Self>) {
        if self.settings.minimize_to_tray && self.tray_available {
            crate::ui::hide_window_to_tray(window);
        } else {
            crate::ui::minimize_window_to_taskbar(window);
        }
    }

    pub(crate) fn handle_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.close_to_tray && self.tray_available {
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
                self.state.master = master;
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
        self.engine_status = self.service.engine_status();
        self.ensure_valid_selection();
    }

    fn refresh_devices_quiet(&mut self) {
        if let Ok(devices) = self.service.list_devices() {
            self.devices = devices;
        }
    }

    pub(crate) fn refresh_devices(&mut self, cx: &mut Context<Self>) {
        match self.service.list_devices() {
            Ok(devices) => {
                self.devices = devices;
                self.push_toast("Audio devices refreshed", ToastKind::Info, cx);
            }
            Err(err) => self.push_toast(err.to_string(), ToastKind::Error, cx),
        }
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
        self.sync_selected_spectrum_channel();
    }

    /// Applies a service result: refreshes the snapshot on success, raises an error toast otherwise.
    pub(crate) fn commit<T>(&mut self, res: crate::Result<T>, cx: &mut Context<Self>) -> Option<T> {
        let out = match res {
            Ok(val) => {
                self.state = self.service.state_snapshot();
                self.ensure_valid_selection();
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

    pub(crate) fn reading_for_channel(&self, id: ChannelId) -> MeterReading {
        self.meters
            .channels
            .iter()
            .find(|m| m.channel_id == id)
            .map(|m| m.reading)
            .unwrap_or_default()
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

    pub(crate) fn channel_slider_input(
        &mut self,
        id: ChannelId,
        bus: OutputBus,
        input: SliderInput,
        cx: &mut Context<Self>,
    ) {
        self.select_channel(id, cx);
        match input {
            SliderInput::Set(r) => self.set_channel_gain(id, bus, ratio_to_gain_db(r), cx),
            SliderInput::Step(d) => self.adjust_channel_gain(id, bus, d, cx),
            SliderInput::Reset => self.set_channel_gain(id, bus, 0.0, cx),
        }
    }

    pub(crate) fn reset_channel_volumes(&mut self, id: ChannelId, cx: &mut Context<Self>) {
        let res = self.service.update_channel(
            id,
            ChannelPatch {
                monitor_gain_db: Some(0.0),
                stream_gain_db: Some(0.0),
                monitor_muted: Some(false),
                stream_muted: Some(false),
                ..Default::default()
            },
        );
        self.commit(res, cx);
    }

    pub(crate) fn toggle_channel_mute(
        &mut self,
        id: ChannelId,
        bus: OutputBus,
        cx: &mut Context<Self>,
    ) {
        let res = self.service.toggle_channel_mute(id, bus);
        self.commit(res, cx);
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
        let res = self.service.add_channel_plugin(id, plugin);
        if self.commit(res, cx).is_some() {
            self.push_toast(format!("Loaded {name}"), ToastKind::Success, cx);
        }
    }

    pub(crate) fn toggle_channel_plugin(
        &mut self,
        ch_id: ChannelId,
        slot_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        let res = self.service.toggle_channel_plugin(ch_id, slot_id);
        self.commit(res, cx);
    }

    pub(crate) fn remove_channel_plugin(
        &mut self,
        ch_id: ChannelId,
        slot_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        let res = self.service.remove_channel_plugin(ch_id, slot_id);
        self.commit(res, cx);
    }

    pub(crate) fn move_channel_plugin(
        &mut self,
        ch_id: ChannelId,
        slot_id: Uuid,
        delta: isize,
        cx: &mut Context<Self>,
    ) {
        let Some(ch) = self.channel(ch_id) else {
            return;
        };
        let mut ids: Vec<Uuid> = ch.plugins.iter().map(|p| p.slot_id).collect();
        let Some(pos) = ids.iter().position(|id| *id == slot_id) else {
            return;
        };
        let target = (pos as isize + delta).clamp(0, ids.len().saturating_sub(1) as isize) as usize;
        if target != pos {
            ids.swap(pos, target);
            let res = self.service.reorder_channel_plugins(ch_id, &ids);
            self.commit(res, cx);
        }
    }

    pub(crate) fn open_plugin_editor(
        &mut self,
        ch_id: ChannelId,
        slot_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        if let Err(err) = self.service.open_plugin_editor(ch_id, slot_id) {
            self.push_toast(err.to_string(), ToastKind::Error, cx);
        }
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
            self.push_toast(format!("Created mix {name}"), ToastKind::Success, cx);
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

    pub(crate) fn toggle_channel_custom_mix(
        &mut self,
        ch_id: ChannelId,
        mix_id: MixId,
        routed: bool,
        cx: &mut Context<Self>,
    ) {
        let res = self
            .service
            .set_channel_mix_send(ch_id, mix_id, None, None, Some(routed));
        self.commit(res, cx);
    }

    pub(crate) fn open_driver_folder(&mut self, cx: &mut Context<Self>) {
        let candidates = [
            PathBuf::from("drivers").join("audlink-vad"),
            std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|d| d.join("drivers").join("audlink-vad")))
                .unwrap_or_else(|| PathBuf::from("drivers")),
        ];
        let dir = candidates
            .into_iter()
            .find(|p| p.is_dir())
            .unwrap_or_else(|| PathBuf::from("drivers/audlink-vad"));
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
        let res = self.service.update_banana_bus(
            bus,
            BusPatch {
                output_device_id: Some(device.unwrap_or_default()),
                ..Default::default()
            },
        );
        self.commit(res, cx);
    }

    pub(crate) fn set_audition_mode(&mut self, mode: AuditionMode, cx: &mut Context<Self>) {
        let res = self.service.set_audition_mode(mode);
        self.commit(res, cx);
    }

    pub(crate) fn set_dual_output_mode(&mut self, mode: DualOutputMode, cx: &mut Context<Self>) {
        let res = self.service.set_dual_output_mode(mode);
        if self.commit(res, cx).is_some() {
            self.settings.dual_output_mode = mode;
            self.save_user_settings();
        }
    }

    pub(crate) fn set_secondary_speakers_device(
        &mut self,
        device: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let cleaned = device.filter(|id| !id.trim().is_empty());
        self.settings.secondary_speakers_device_id = cleaned.clone();
        self.save_user_settings();
        self.set_bus_device(BananaBus::A2, cleaned, cx);
        let _ = self
            .service
            .set_dual_output_mirror(!self.settings.voicemeeter_mode);
        self.state = self.service.state_snapshot();
        cx.notify();
    }

    pub(crate) fn set_voicemeeter_mode(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.settings.voicemeeter_mode != enabled {
            self.settings.voicemeeter_mode = enabled;
            self.save_user_settings();
            let res = self.service.set_dual_output_mirror(!enabled);
            self.commit(res, cx);
        }
    }

    pub(crate) fn set_horizontal_mixer(&mut self, horizontal: bool, cx: &mut Context<Self>) {
        if self.settings.horizontal_mixer != horizontal {
            self.settings.horizontal_mixer = horizontal;
            self.save_user_settings();
            cx.notify();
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
            self.meters = MeterSnapshot::default();
        }
    }

    pub(crate) fn activate_profile(&mut self, name: &str, cx: &mut Context<Self>) {
        let res = self.service.activate_profile(name);
        if self.commit(res, cx).is_some() {
            self.profiles = self.service.list_profiles().unwrap_or_default();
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
        let res = self.service.reset_to_default_studio();
        if self.commit(res, cx).is_some() {
            self.push_toast("Studio defaults restored", ToastKind::Success, cx);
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
            self.service.start_recording(self.record_source)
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

    pub(crate) fn set_record_source(&mut self, bus: OutputBus, cx: &mut Context<Self>) {
        if !self.recorder.is_recording {
            self.record_source = bus;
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
        if self.prefs.ui_mode != mode {
            self.prefs.ui_mode = mode;
            self.settings.pro_mode = mode == UiMode::Pro;
            self.save_user_settings();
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
            cx.notify();
        }
    }

    pub(crate) fn set_accent_color(&mut self, accent: AccentColor, cx: &mut Context<Self>) {
        if self.settings.accent_color != accent {
            self.settings.accent_color = accent;
            self.save_user_settings();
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
                let target = self
                    .state
                    .channels
                    .iter()
                    .find(|c| c.kind == ChannelKind::Mic)
                    .or_else(|| self.state.channels.first())
                    .map(|c| c.id);
                if let Some(id) = target {
                    self.toggle_channel_mute(id, OutputBus::Stream, cx);
                }
            }
            HotkeyAction::CycleAudition => {
                let next = next_audition_mode(self.state.master.effective_audition_mode());
                self.set_audition_mode(next, cx);
            }
            HotkeyAction::CycleDualOutput => {
                let next = next_dual_output_mode(self.state.master.dual_output_mode);
                self.set_dual_output_mode(next, cx);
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
                        "AudLink will launch at Windows startup"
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
        };
        let res = self.service.reconfigure_engine(next);
        if self.commit(res, cx).is_some() {
            self.engine_status = self.service.engine_status();
            self.settings.sample_rate = next.sample_rate;
            self.settings.buffer_frames = next.buffer_frames;
            self.settings.exclusive_mode = next.exclusive_mode;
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
        if self.popover.take().is_some() {
            if self.focused_field == Some(TextFieldId::SourceSearch) {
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
            TextFieldId::ChannelRename(_) | TextFieldId::MixRename(_) => &mut self.rename_draft,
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
            if field == TextFieldId::SourceSearch {
                self.popover = None;
            }
            cx.notify();
            return;
        }
        if key.eq_ignore_ascii_case("enter") {
            match field {
                TextFieldId::ChannelRename(id) => {
                    let name = self.rename_draft.trim().to_owned();
                    self.focused_field = None;
                    if !name.is_empty() {
                        let res = self.service.rename_channel(id, &name);
                        self.commit(res, cx);
                    }
                }
                TextFieldId::MixRename(id) => {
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

    fn handle_key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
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
            if self.onboarding.is_some() {
                self.skip_onboarding(cx);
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
        if self.fx_sheet.is_some() || self.popover.is_some() {
            if action == ShortcutAction::Dismiss {
                if self.popover.take().is_none() {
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
                        self.toggle_channel_mute(id, OutputBus::Monitor, cx)
                    }
                    ShortcutAction::ToggleSelectedStreamMute => {
                        self.toggle_channel_mute(id, OutputBus::Stream, cx)
                    }
                    ShortcutAction::ToggleSelectedSolo => self.toggle_channel_solo(id, cx),
                    ShortcutAction::ToggleSelectedLink => self.toggle_channel_link(id, cx),
                    ShortcutAction::ToggleSelectedDspBypass => self.toggle_fx_bypass(id, cx),
                    ShortcutAction::AdjustSelectedMonitorGain(delta) => {
                        self.adjust_channel_gain(id, OutputBus::Monitor, delta, cx)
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

    fn render_titlebar(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let pro = self.is_pro();
        let running = self.engine_status.running;
        let hidden = self.hidden_count();

        let brand = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .pl(px(16.0))
            .pr(px(8.0))
            .h_full()
            .window_control_area(WindowControlArea::Drag)
            .child(brand_mark(30.0, &p))
            .child(
                div()
                    .text_size(px(15.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("AudLink"),
            )
            .child(div().size(px(8.0)).rounded(px(RADIUS_PILL)).bg(if running {
                p.mint
            } else {
                p.ink3
            }));

        let simple_action: ViewAction = Rc::new(|v, cx| v.set_ui_mode(UiMode::Simple, cx));
        let pro_action: ViewAction = Rc::new(|v, cx| v.set_ui_mode(UiMode::Pro, cx));
        let mode = segmented(
            "mode",
            vec![
                ("Simple".into(), !pro, simple_action),
                ("Pro".into(), pro, pro_action),
            ],
            &p,
            cx,
        );

        let theme_icon = if self.is_dark() { SUN } else { MOON };

        let actions = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .pr(px(8.0))
            .child(
                icon_button("tb-help", HELP_CIRCLE, p.ink2, &p)
                    .size(px(32.0))
                    .on_click(cx.listener(|view, _, _, cx| view.toggle_help(cx))),
            )
            .when(self.active_page == NavPage::Mixer, |d| {
                d.child(Self::popover_opener(
                    button("tb-add", Some(PLUS), "Add Channel", &p).h(px(32.0)),
                    PopoverKind::Add,
                    cx,
                ))
                .when(hidden > 0, |d| {
                    d.child(Self::popover_opener(
                        button("tb-hidden", Some(EYE), format!("Hidden ({hidden})"), &p)
                            .h(px(32.0)),
                        PopoverKind::Hidden,
                        cx,
                    ))
                })
            })
            .when_some(
                match &self.update_status {
                    UpdateStatus::Available(rel) => Some(rel.version.clone()),
                    _ => None,
                },
                |d, version| {
                    d.child(
                        div()
                            .id("tb-update")
                            .h(px(28.0))
                            .px(px(10.0))
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .rounded(px(RADIUS_PILL))
                            .bg(alpha(p.blue, 0.16))
                            .text_color(p.blue)
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .hover(|s| s.bg(alpha(p.blue, 0.26)))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(
                                cx.listener(|view, _, _, cx| view.navigate(NavPage::Settings, cx)),
                            )
                            .child(icon(ARROW_DOWN, 14.0, p.blue))
                            .child(format!("Update v{version}")),
                    )
                },
            )
            .child(
                icon_button("tb-mini", MINI_WINDOW, p.ink2, &p)
                    .size(px(32.0))
                    .on_click(cx.listener(|view, _, window, cx| view.toggle_mini_mode(window, cx))),
            )
            .child(
                icon_button("tb-theme", theme_icon, p.ink2, &p)
                    .size(px(32.0))
                    .on_click(cx.listener(|view, _, _, cx| view.toggle_appearance(cx))),
            );

        let win_btn = |id: &'static str, data: &'static [u8], hover: Hsla| {
            div()
                .id(id)
                .w(px(44.0))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(icon(data, 16.0, p.ink2))
        };
        let max_icon = if crate::ui::is_window_maximized(window) {
            WIN_RESTORE
        } else {
            WIN_MAX
        };
        let window_controls = div()
            .flex()
            .h_full()
            .child(
                win_btn("win-min", WIN_MIN, p.hover)
                    .on_click(cx.listener(|view, _, window, cx| view.handle_minimize(window, cx))),
            )
            .child(win_btn("win-max", max_icon, p.hover).on_click(cx.listener(
                |_, _, window, cx| {
                    crate::ui::toggle_maximize_window(window);
                    cx.notify();
                },
            )))
            .child(
                win_btn("win-close", WIN_CLOSE, p.red)
                    .on_click(cx.listener(|view, _, window, cx| view.handle_close(window, cx))),
            );

        let drag_spacer = || {
            div()
                .flex_1()
                .h_full()
                .window_control_area(WindowControlArea::Drag)
        };

        div()
            .h(px(TITLEBAR_HEIGHT_PX))
            .flex_none()
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .bg(p.titlebar)
            .border_b_1()
            .border_color(p.hairline)
            .child(brand)
            .child(drag_spacer())
            .child(mode)
            .child(drag_spacer())
            .child(actions)
            .child(window_controls)
    }

    fn render_empty_deck(&self, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let hidden = self.hidden_count();
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.0))
            .child(
                div()
                    .text_size(px(17.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("No channels shown"),
            )
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(p.ink2)
                    .child("Add a running app, audio device, or restore the studio layout."),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(
                        button("empty-reset", None, "Restore Defaults", &p)
                            .on_click(cx.listener(|view, _, _, cx| view.reset_studio(cx))),
                    )
                    .when(hidden > 0, |d| {
                        d.child(
                            button("empty-show", Some(EYE), "Show Hidden", &p)
                                .on_click(cx.listener(|view, _, _, cx| view.show_all_hidden(cx))),
                        )
                    })
                    .child(Self::popover_opener(
                        button("empty-add", Some(PLUS), "Add Channel", &p),
                        PopoverKind::Add,
                        cx,
                    )),
            )
    }

    fn render_mixer_page(&self, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let horizontal = self.settings.horizontal_mixer;
        let visible: Vec<ChannelState> = self
            .state
            .channels
            .iter()
            .filter(|c| !c.hidden)
            .cloned()
            .collect();

        // Compact mixer header bar: channel count + active mode badges + Vertical | Horizontal toggle
        let layout_btn =
            |id: &'static str, glyph: &'static [u8], label: &'static str, active: bool| {
                div()
                    .id(id)
                    .h(px(24.0))
                    .px(px(9.0))
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .rounded(px(RADIUS_CONTROL - 1.0))
                    .text_size(px(11.5))
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(if active { p.ink } else { p.ink2 })
                    .when(active, |d| d.bg(p.elevated).shadow_sm())
                    .when(!active, |d| d.hover(|s| s.text_color(p.ink)))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(icon(glyph, 13.0, if active { p.blue } else { p.ink3 }))
                    .child(label)
            };

        let layout_toggle = div()
            .flex()
            .items_center()
            .p(px(2.0))
            .gap(px(2.0))
            .rounded(px(RADIUS_CONTROL + 1.0))
            .bg(p.inset)
            .border_1()
            .border_color(p.subtle)
            .child(
                layout_btn("mix-layout-v", LAYOUT_VERTICAL, "Vertical", !horizontal)
                    .on_click(cx.listener(|view, _, _, cx| view.set_horizontal_mixer(false, cx))),
            )
            .child(
                layout_btn("mix-layout-h", LAYOUT_HORIZONTAL, "Horizontal", horizontal)
                    .on_click(cx.listener(|view, _, _, cx| view.set_horizontal_mixer(true, cx))),
            );

        let show_deck_scroll_btns = !horizontal && visible.len() > 4;
        let scroll_btns = show_deck_scroll_btns.then(|| {
            let offset_x = f32::from(self.channel_deck_scroll.offset().x);
            let max_x = f32::from(self.channel_deck_scroll.max_offset().x).max(0.0);
            let at_start = offset_x >= -1.0;
            let at_end = max_x > 0.5 && offset_x <= -max_x + 1.0;

            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(
                    icon_button(
                        "deck-scroll-left",
                        CHEVRON_LEFT,
                        if at_start { p.ink3 } else { p.ink2 },
                        &p,
                    )
                    .size(px(26.0))
                    .bg(p.inset)
                    .border_1()
                    .border_color(p.subtle)
                    .when(at_start, |d| d.opacity(0.55))
                    .on_click(cx.listener(|view, _, _, cx| {
                        shift_scroll_x(&view.channel_deck_scroll, 220.0);
                        cx.notify();
                    })),
                )
                .child(
                    icon_button(
                        "deck-scroll-right",
                        CHEVRON_RIGHT,
                        if at_end { p.ink3 } else { p.ink2 },
                        &p,
                    )
                    .size(px(26.0))
                    .bg(p.inset)
                    .border_1()
                    .border_color(p.subtle)
                    .when(at_end, |d| d.opacity(0.55))
                    .on_click(cx.listener(|view, _, _, cx| {
                        shift_scroll_x(&view.channel_deck_scroll, -220.0);
                        cx.notify();
                    })),
                )
        });

        let header_controls = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .children(scroll_btns)
            .child(layout_toggle);

        let mixer_header = div()
            .flex_none()
            .w_full()
            .px(px(16.0))
            .pt(px(10.0))
            .pb(px(2.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.ink2)
                            .child(format!("{} Channels", visible.len())),
                    )
                    .when(self.settings.audiophile_mode, |d| {
                        d.child(
                            div()
                                .h(px(20.0))
                                .px(px(8.0))
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .rounded(px(RADIUS_PILL))
                                .bg(alpha(p.mint, 0.14))
                                .border_1()
                                .border_color(alpha(p.mint, 0.35))
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.mint)
                                .child(icon(AUDIOPHILE_WAVE, 11.0, p.mint))
                                .child("Audiophile"),
                        )
                    })
                    .when(self.settings.voicemeeter_mode, |d| {
                        d.child(
                            div()
                                .h(px(20.0))
                                .px(px(8.0))
                                .flex()
                                .items_center()
                                .rounded(px(RADIUS_PILL))
                                .bg(alpha(p.amber, 0.14))
                                .border_1()
                                .border_color(alpha(p.amber, 0.35))
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.amber)
                                .child("Voicemeeter A1–B2"),
                        )
                    }),
            )
            .child(header_controls);

        let deck = if visible.is_empty() {
            self.render_empty_deck(cx).into_any_element()
        } else if horizontal {
            let mut list = div()
                .w_full()
                .max_w(px(1120.0))
                .mx_auto()
                .flex()
                .flex_col()
                .gap(px(8.0));
            for ch in &visible {
                list = list.child(self.render_horizontal_channel_card(ch, cx));
            }
            div()
                .id("channel-deck-h")
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .overflow_y_scroll()
                .px(px(16.0))
                .py(px(12.0))
                .child(list)
                .into_any_element()
        } else {
            let mut inner = div()
                .flex_none()
                .h_full()
                .flex()
                .flex_row()
                .items_stretch()
                .justify_start()
                .gap(px(12.0))
                .px(px(16.0));
            for ch in &visible {
                inner = inner.child(self.render_channel_card(ch, cx));
            }
            let deck_scroll = self.channel_deck_scroll.clone();
            div()
                .id("channel-deck")
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .flex()
                .flex_row()
                .items_stretch()
                .py(px(12.0))
                .overflow_x_scroll()
                .track_scroll(&self.channel_deck_scroll)
                .on_scroll(cx.listener(move |_, _ev: &ScrollEvent, _, cx| {
                    // GPUI's built-in scroll listener translates both horizontal trackpad `delta.x`
                    // and vertical mousewheel `delta.y` into `offset.x` on an `overflow_x_scroll`
                    // container; clamp cleanly to `[-max_offset.x, 0.0]` and stop propagation.
                    let max_x = f32::from(deck_scroll.max_offset().x).max(0.0);
                    if max_x > 0.5 {
                        shift_scroll_x(&deck_scroll, 0.0);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .child(inner)
                .into_any_element()
        };

        div()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .flex()
            .flex_col()
            .child(mixer_header)
            .child(deck)
            .child(self.render_dock(cx))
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

impl Render for MixerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette();
        let toasts = self.render_toasts(cx);

        if self.mini_mode {
            return div()
                .id("audlink-mini-root")
                .track_focus(&self.focus_handle)
                .on_key_down(cx.listener(|view, event: &KeyDownEvent, _, cx| {
                    view.handle_key_down(event, cx);
                }))
                .relative()
                .size_full()
                .bg(p.canvas)
                .text_color(p.ink)
                .text_size(px(13.0))
                .child(self.render_mini_mode(window, cx))
                .when_some(toasts, |d, el| d.child(gpui::deferred(el).with_priority(4)));
        }

        let page_inner = match self.active_page {
            NavPage::Mixer => self.render_mixer_page(cx).into_any_element(),
            NavPage::Soundboard => self.render_soundboard_page(cx).into_any_element(),
            NavPage::Recorder => self.render_recorder_page(cx).into_any_element(),
            NavPage::Effects => self.render_effects_page(cx).into_any_element(),
            NavPage::Routing => self.render_routing_page(cx).into_any_element(),
            NavPage::Settings => self.render_settings_page(cx).into_any_element(),
        };
        let page_content = div()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .flex()
            .flex_col()
            .child(page_inner)
            .with_animation(
                ElementId::Name(format!("page-enter-{}", self.page_nonce).into()),
                Animation::new(Duration::from_millis(180)).with_easing(ease_out_quint()),
                |el, delta| el.opacity(0.35 + 0.65 * delta),
            );

        let popover = self.render_popover_layer(window, cx);
        let fx_sheet = self.render_fx_sheet(cx);
        let onboarding = self.render_onboarding(cx);
        let help = self.render_help_overlay(cx);

        div()
            .id("audlink-root")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|view, event: &KeyDownEvent, _, cx| {
                view.handle_key_down(event, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, _, _, cx| view.blur_text_field(cx)),
            )
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.canvas)
            .text_color(p.ink)
            .text_size(px(13.0))
            .child(self.render_titlebar(window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .flex()
                    .flex_row()
                    .child(self.render_sidebar(cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .h_full()
                            .flex()
                            .flex_col()
                            .child(page_content),
                    ),
            )
            .when_some(popover, |d, el| {
                d.child(gpui::deferred(el).with_priority(1))
            })
            .when_some(fx_sheet, |d, el| {
                d.child(gpui::deferred(el).with_priority(3))
            })
            .when_some(onboarding, |d, el| {
                d.child(gpui::deferred(el).with_priority(3))
            })
            .when_some(help, |d, el| d.child(gpui::deferred(el).with_priority(3)))
            .when_some(toasts, |d, el| d.child(gpui::deferred(el).with_priority(4)))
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
}
