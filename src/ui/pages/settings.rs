//! Apple macOS System Settings-style Settings page backed by `UserSettings` (atomic JSON save).

use std::path::Path;
use std::rc::Rc;

use gpui::{
    div, prelude::*, px, Context, Div, ElementId, FontWeight, IntoElement, MouseButton, Stateful,
};

use crate::domain::models::{AudioDirection, DualOutputMode};
use crate::plugins::default_scan_dirs;
use crate::system::hotkeys::format_hotkey_label;
use crate::system::settings::{
    AccentColor, HotkeyAction, PotatoAppsDisplay, ThemeId, THEME_GROUPS,
};
use crate::system::state_store::{default_state_path, flush_mixer_state};
use crate::system::updater::{
    check_for_update, current_install_mode, download_and_apply_update, UpdateCheckOutcome,
};
use crate::ui::components::controls::{
    button, danger_icon_button, primary_button, segmented, switch, text_input, toggle_pill,
    TextFieldId, ViewAction,
};
use crate::ui::design::icons::{
    icon, CHECK, CHEVRON_DOWN, COFFEE, DOWNLOAD, FOLDER, GEAR, LINK, PLUS, REFRESH, SHIELD_CHECK,
    SLIDERS, SPARKLES, SPEAKERS_DUAL, TRASH, UPLOAD,
};
use crate::ui::design::theme::{alpha, ink_on, Palette};
use crate::ui::design::tokens::{RADIUS_CARD, RADIUS_CONTROL, RADIUS_PILL};
use crate::ui::design::typography::{
    tabular_nums, MONO_FONT_FAMILY, TEXT_CAPTION, TEXT_CONTROL, TEXT_PAGE_TITLE, TEXT_SECTION,
};
use crate::ui::model::device_display_name;
use crate::ui::overlays::popovers::{PopoverKind, ToastKind};
use crate::ui::pages::{page_column, page_scaffold};
use crate::ui::state::{MixerView, UpdateStatus};

const SAMPLE_RATE_CHOICES: [(u32, &str); 3] =
    [(44_100, "44.1 kHz"), (48_000, "48 kHz"), (96_000, "96 kHz")];
const BUFFER_FRAME_CHOICES: [u32; 3] = [128, 256, 512];

/// Category filter tabs at the top of Settings for instant zero-scroll access.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum SettingsTab {
    #[default]
    All,
    Appearance,
    Audio,
    PluginsAndImport,
    Keybinds,
    System,
}

impl SettingsTab {
    const ALL: [(Self, &'static str); 6] = [
        (Self::All, "All"),
        (Self::Appearance, "Appearance"),
        (Self::Audio, "Audio"),
        (Self::PluginsAndImport, "Plugins & Import"),
        (Self::Keybinds, "Keybinds"),
        (Self::System, "System"),
    ];

    fn shows(self, section: Self) -> bool {
        self == Self::All || self == section
    }
}

fn settings_group(title: &'static str, p: &Palette) -> Div {
    div()
        .p(px(20.0))
        .rounded(px(RADIUS_CARD))
        .bg(p.bg_surface)
        .border_1()
        .border_color(p.border_subtle)
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .text_size(px(TEXT_SECTION))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_primary)
                .child(title),
        )
}

fn setting_row(
    title: impl Into<gpui::SharedString>,
    subtitle: impl Into<gpui::SharedString>,
    control: impl IntoElement,
    p: &Palette,
) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.0))
        .py(px(4.0))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(TEXT_CONTROL))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_primary)
                        .child(title.into()),
                )
                .child(
                    div()
                        .text_size(px(TEXT_CAPTION))
                        .text_color(p.text_muted)
                        .child(subtitle.into()),
                ),
        )
        .child(control)
}

impl MixerView {
    pub(crate) fn render_settings_page(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.palette();
        let s = &self.settings;

        let header = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(
                div()
                    .size(px(38.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(RADIUS_CARD))
                    .bg(p.accent_subtle)
                    .child(icon(GEAR, 20.0, p.accent)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(px(TEXT_PAGE_TITLE))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Settings"),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_CONTROL))
                            .text_color(p.text_secondary)
                            .child("Saved automatically to AudTato settings.json"),
                    ),
            );

        let tab = self.settings_tab;
        let tab_bar = SettingsTab::ALL.into_iter().fold(
            div().flex().flex_wrap().items_center().gap(px(6.0)),
            |row, (choice, label)| {
                row.child(
                    toggle_pill(
                        ElementId::Name(format!("set-tab-{choice:?}").into()),
                        label,
                        tab == choice,
                        p.accent,
                        &p,
                    )
                    .h(px(28.0))
                    .px(px(12.0))
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if view.settings_tab != choice {
                            view.settings_tab = choice;
                            cx.notify();
                        }
                    })),
                )
            },
        );

        // 1. Windows Startup & System Tray
        let startup_card = settings_group("Windows Startup & System Tray", &p)
            .child(setting_row(
                "Launch AudTato at Windows startup",
                "Registers AudTato under current-user login items",
                switch(
                    "set-launch-startup",
                    s.launch_at_startup,
                    p.accent,
                    &p,
                    cx,
                    |view, cx| view.set_launch_at_startup(!view.settings.launch_at_startup, cx),
                ),
                &p,
            ))
            .child(setting_row(
                "Start minimized to tray",
                "Starts hidden to tray at Windows login; manual launches always open the window",
                switch(
                    "set-start-min",
                    s.start_minimized,
                    p.accent,
                    &p,
                    cx,
                    |view, cx| view.set_start_minimized(!view.settings.start_minimized, cx),
                ),
                &p,
            ))
            .child(div().h(px(1.0)).w_full().bg(p.bg_subtle))
            .child(setting_row(
                "Minimize to system tray",
                "Hide AudTato to the tray when clicking the minimize button",
                switch(
                    "set-min-tray",
                    s.minimize_to_tray,
                    p.accent,
                    &p,
                    cx,
                    |view, cx| {
                        view.settings.minimize_to_tray = !view.settings.minimize_to_tray;
                        view.save_user_settings();
                        cx.notify();
                    },
                ),
                &p,
            ))
            .child(setting_row(
                "Close button minimizes to tray",
                "Keep mixing in the background when closing the window (Quit from tray menu to exit)",
                switch(
                    "set-close-tray",
                    s.close_to_tray,
                    p.accent,
                    &p,
                    cx,
                    |view, cx| {
                        view.settings.close_to_tray = !view.settings.close_to_tray;
                        view.save_user_settings();
                        cx.notify();
                    },
                ),
                &p,
            ));

        // 2. Audio Engine & Listening (Dual Output + Audiophile Mode)
        let mut sr_row = div().flex().items_center().gap(px(6.0));
        for (rate, label) in SAMPLE_RATE_CHOICES {
            sr_row = sr_row.child(
                toggle_pill(
                    ElementId::Name(format!("set-sr-{rate}").into()),
                    label,
                    self.draft_sample_rate == rate,
                    p.accent,
                    &p,
                )
                .h(px(26.0))
                .px(px(10.0))
                .font_family(MONO_FONT_FAMILY)
                .font_features(tabular_nums())
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.draft_sample_rate = rate;
                    cx.notify();
                })),
            );
        }

        let mut buf_row = div().flex().items_center().gap(px(6.0));
        for frames in BUFFER_FRAME_CHOICES {
            let ms = (frames as f32 / self.draft_sample_rate.max(1) as f32) * 1000.0;
            buf_row = buf_row.child(
                toggle_pill(
                    ElementId::Name(format!("set-buf-{frames}").into()),
                    format!("{frames} ({ms:.1} ms)"),
                    self.draft_buffer_frames == frames,
                    p.accent,
                    &p,
                )
                .h(px(26.0))
                .px(px(10.0))
                .font_family(MONO_FONT_FAMILY)
                .font_features(tabular_nums())
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.draft_buffer_frames = frames;
                    cx.notify();
                })),
            );
        }

        let engine_dirty = self.draft_sample_rate != self.state.engine.sample_rate
            || self.draft_buffer_frames != self.state.engine.buffer_frames
            || self.draft_exclusive_mode != self.state.engine.exclusive_mode
            || self.draft_safe_buffer_mode != self.state.engine.safe_buffer_mode;

        let vm = self.state.master.voicemeeter_mode;
        let outputs = self.devices_in(AudioDirection::Output);
        // Strictly scoped to Wave Link's Secondary Speakers preference so Potato's independent
        // A2 hardware bus never bleeds into Wave Link Settings.
        let secondary_id = if !vm && self.state.master.dual_output_mirror_audition {
            self.state
                .master
                .a2
                .output_device_id
                .as_deref()
                .filter(|id| !id.trim().is_empty())
                .or_else(|| {
                    s.secondary_speakers_device_id
                        .as_deref()
                        .filter(|id| !id.trim().is_empty())
                })
        } else {
            s.secondary_speakers_device_id
                .as_deref()
                .filter(|id| !id.trim().is_empty())
        };
        let secondary_configured = secondary_id.is_some();
        let secondary_connected = secondary_id.is_some_and(|id| outputs.iter().any(|d| d.id == id));
        let secondary_active = self.has_secondary_speakers();
        let secondary_name =
            device_display_name(secondary_id, &outputs, "Disabled (Single Output)");
        let primary_label = self.state.master.monitor_display_name().to_owned();
        let compact_sec_label = |raw: &str| -> String {
            let trimmed = raw
                .strip_prefix("Speakers (")
                .or_else(|| raw.strip_prefix("Headphones ("))
                .and_then(|v| v.strip_suffix(')'))
                .unwrap_or(raw)
                .trim();
            let mut chars = trimmed.chars();
            let short: String = chars.by_ref().take(12).collect();
            if chars.next().is_some() {
                format!("{short}…")
            } else if short.is_empty() {
                "Speakers".to_owned()
            } else {
                short
            }
        };
        let secondary_short = compact_sec_label(&secondary_name);
        let secondary_conflict = secondary_configured && !secondary_active;
        let secondary_picker = Self::popover_opener(
            div()
                .id("set-sec-speakers")
                .w(px(230.0))
                .h(px(28.0))
                .px(px(10.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .rounded(px(RADIUS_CONTROL))
                .bg(p.bg_elevated)
                .border_1()
                .border_color(if secondary_conflict {
                    alpha(p.warn, 0.55)
                } else {
                    p.border_subtle
                })
                .cursor_pointer()
                .hover(|st| st.bg(p.bg_hover).border_color(p.border_default))
                .child(icon(
                    SPEAKERS_DUAL,
                    14.0,
                    if secondary_conflict {
                        p.warn
                    } else {
                        p.text_accent
                    },
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(TEXT_CONTROL))
                        .text_color(p.text_primary)
                        .child(secondary_name),
                )
                .child(icon(CHEVRON_DOWN, 11.0, p.text_secondary)),
            PopoverKind::SecondarySpeakers,
            cx,
        );

        let dual_mode = self.state.master.dual_output_mode;
        let out_primary: ViewAction =
            Rc::new(|v, cx| v.set_dual_output_mode(DualOutputMode::Primary, cx));
        let out_secondary: ViewAction =
            Rc::new(|v, cx| v.set_dual_output_mode(DualOutputMode::Secondary, cx));
        let out_both: ViewAction =
            Rc::new(|v, cx| v.set_dual_output_mode(DualOutputMode::Both, cx));

        let active_latency_ms = f64::from(self.engine_status.buffer_frames) * 1000.0
            / f64::from(self.engine_status.sample_rate.max(1));
        let fmt_summary = if self.engine_status.output_format.is_empty() {
            "32-bit Float Shared".to_owned()
        } else {
            self.engine_status.output_format.clone()
        };

        let audio_card = settings_group("Audio Engine & Listening", &p)
            .child(setting_row(
                "Sample Rate",
                format!("Active: {} Hz", self.engine_status.sample_rate),
                sr_row,
                &p,
            ))
            .child(setting_row(
                "Buffer Size",
                format!(
                    "Active: {} frames ({active_latency_ms:.1} ms · {} XRuns)",
                    self.engine_status.buffer_frames, self.engine_status.xrun_count
                ),
                buf_row,
                &p,
            ))
            .child(setting_row(
                "Exclusive Mode (WASAPI)",
                "Direct hardware access (auto-negotiates 32f / 24-bit / 16-bit PCM); disables shared desktop playback on that endpoint",
                switch(
                    "set-exclusive",
                    self.draft_exclusive_mode,
                    p.warn,
                    &p,
                    cx,
                    |view, cx| {
                        view.draft_exclusive_mode = !view.draft_exclusive_mode;
                        cx.notify();
                    },
                ),
                &p,
            ))
            .child(setting_row(
                "Laptop / Headset Anti-Stutter Mode",
                "Enables adaptive jitter cushion and extra shared output headroom for inline-mic IEMs, laptop codecs, and Bluetooth",
                switch(
                    "set-safe-buffer",
                    self.draft_safe_buffer_mode,
                    p.accent,
                    &p,
                    cx,
                    |view, cx| {
                        view.draft_safe_buffer_mode = !view.draft_safe_buffer_mode;
                        cx.notify();
                    },
                ),
                &p,
            ))
            .child(
                div()
                    .pt(px(4.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_size(px(TEXT_CAPTION))
                                    .font_family(MONO_FONT_FAMILY)
                                    .font_features(tabular_nums())
                                    .text_color(p.text_muted)
                                    .child(format!(
                                        "Backend: {} ({fmt_summary}) · API {}",
                                        self.engine_status.backend_name, self.config.bind_addr
                                    )),
                            )
                            .when(self.engine_status.virtual_mic_isolated, |d| {
                                d.child(
                                    div()
                                        .h(px(20.0))
                                        .px(px(7.0))
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .rounded(px(RADIUS_PILL))
                                        .bg(alpha(p.success, 0.14))
                                        .border_1()
                                        .border_color(alpha(p.success, 0.35))
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.success)
                                        .child(icon(SHIELD_CHECK, 11.0, p.success))
                                        .child("Virtual Mic Shielded (Exclusive)"),
                                )
                            }),
                    )
                    .child(
                        primary_button("set-apply-engine", "Apply Engine Settings", &p)
                            .when(!engine_dirty, |d| d.opacity(0.72))
                            .on_click(
                                cx.listener(|view, _, _, cx| view.apply_engine_settings(cx)),
                            ),
                    ),
            )
            .child(div().h(px(1.0)).w_full().bg(p.bg_subtle))
            .child(setting_row(
                "Audiophile Mode",
                "Bit-transparent 0 dB listening: bypasses coloration on music/listening channels, prefers 48/96 kHz low-jitter playback & optional Exclusive WASAPI",
                switch(
                    "set-audiophile",
                    s.audiophile_mode,
                    p.success,
                    &p,
                    cx,
                    |view, cx| view.set_audiophile_mode(!view.settings.audiophile_mode, cx),
                ),
                &p,
            ))
            .child(div().h(px(1.0)).w_full().bg(p.bg_subtle))
            .child(setting_row(
                "Low-Resource / Eco Laptop Mode",
                "Reduces meter cadence to 15 Hz, skips heavy FFT spectrum rendering, and lowers CPU/GPU load on older laptops",
                switch(
                    "set-low-resource",
                    s.low_resource_mode,
                    p.accent,
                    &p,
                    cx,
                    |view, cx| view.set_low_resource_mode(!view.settings.low_resource_mode, cx),
                ),
                &p,
            ))
            .when(!vm, |d| {
                d.child(setting_row(
                    "Auto-separate running apps on launch",
                    "Automatically assigns active audio apps (Discord, Spotify, Browser, Games) to separate Wave Link channels when AudTato starts",
                    switch(
                        "set-auto-sep-launch",
                        s.auto_separate_apps_on_launch,
                        p.accent,
                        &p,
                        cx,
                        |view, cx| {
                            view.set_auto_separate_apps_on_launch(
                                !view.settings.auto_separate_apps_on_launch,
                                cx,
                            )
                        },
                    ),
                    &p,
                ))
                .child(div().h(px(1.0)).w_full().bg(p.bg_subtle))
                .child(setting_row(
                    "Secondary Speakers (Dual Physical Output)",
                    if secondary_active {
                        format!(
                            "Mirrors {primary_label} onto a second physical output; switch below, via Ctrl+Shift+O, or in the Mixer"
                        )
                    } else if secondary_configured && !self.state.master.dual_output_mirror_audition {
                        format!(
                            "Dual-output mirroring is paused via API (A2 is independent); pick a device here to re-enable mirroring for {primary_label}"
                        )
                    } else if secondary_configured && !secondary_connected {
                        "Selected output is currently disconnected; reconnect it or pick another second physical output (or Disabled)".to_owned()
                    } else if secondary_configured {
                        format!(
                            "Matches {primary_label}'s current output device; pick a different second physical output (or Disabled) to mirror {primary_label}"
                        )
                    } else {
                        format!(
                            "Optional second physical speaker/headset to mirror {primary_label} with instant 1-click switching (Ctrl+Shift+O)"
                        )
                    },
                    secondary_picker,
                    &p,
                ))
                .when(secondary_active, |d| {
                    let desc = format!(
                        "Live physical output routing for {primary_label} ({primary_label}, {secondary_short}, or Both)"
                    );
                    d.child(setting_row(
                        "Active Listening Output",
                        desc,
                        segmented(
                            "set-dual-output-mode",
                            vec![
                                (
                                    primary_label.clone().into(),
                                    dual_mode == DualOutputMode::Primary,
                                    out_primary,
                                ),
                                (
                                    secondary_short.into(),
                                    dual_mode == DualOutputMode::Secondary,
                                    out_secondary,
                                ),
                                ("Both".into(), dual_mode == DualOutputMode::Both, out_both),
                            ],
                            &p,
                            cx,
                        ),
                        &p,
                    ))
                })
            });

        // 3. VST Plugin Scan Folders
        let mut default_dirs_col = div().flex().flex_col().gap(px(4.0));
        for dir in default_scan_dirs() {
            let exists = dir.is_dir();
            default_dirs_col = default_dirs_col.child(
                div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(RADIUS_CONTROL - 1.0))
                    .bg(p.bg_inset)
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().size(px(6.0)).rounded(px(RADIUS_PILL)).bg(if exists {
                        p.success
                    } else {
                        p.text_muted
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .text_size(px(TEXT_CAPTION))
                            .text_color(if exists {
                                p.text_secondary
                            } else {
                                p.text_muted
                            })
                            .child(dir.display().to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(p.text_muted)
                            .child(if exists { "Default" } else { "Not found" }),
                    ),
            );
        }

        let mut custom_dirs_col = div().flex().flex_col().gap(px(4.0));
        for (idx, path) in s.vst_scan_paths.iter().enumerate() {
            let exists = Path::new(path).is_dir();
            let path_rm = path.clone();
            custom_dirs_col = custom_dirs_col.child(
                div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(RADIUS_CONTROL - 1.0))
                    .bg(p.bg_inset)
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().size(px(6.0)).rounded(px(RADIUS_PILL)).bg(if exists {
                        p.accent
                    } else {
                        p.warn
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .text_size(px(TEXT_CONTROL))
                            .text_color(p.text_primary)
                            .child(path.clone()),
                    )
                    .child(
                        danger_icon_button(
                            ElementId::Name(format!("set-vst-rm-{idx}").into()),
                            TRASH,
                            p.text_muted,
                            &p,
                        )
                        .size(px(24.0))
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.remove_vst_scan_path(&path_rm, cx);
                        })),
                    ),
            );
        }

        let vst_card = settings_group("VST3 / VST2 / CLAP Plugin Scan Folders", &p)
            .child(
                div()
                    .text_size(px(TEXT_CAPTION))
                    .text_color(p.text_muted)
                    .child("Plugins load asynchronously off the UI thread with automatic Safe-Boot crash recovery."),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().flex_1().child(text_input(
                        "set-vst-path-input",
                        TextFieldId::VstScanPath,
                        &self.vst_path_draft,
                        r"Add custom plugin folder (e.g. D:\Audio\VST3)",
                        Some(FOLDER),
                        self.focused_field == Some(TextFieldId::VstScanPath),
                        &p,
                        cx,
                    )))
                    .child(
                        button("set-vst-add", Some(PLUS), "Add Folder", &p)
                            .on_click(cx.listener(|view, _, _, cx| view.add_vst_scan_path(cx))),
                    )
                    .child(
                        button(
                            "set-vst-rescan",
                            Some(REFRESH),
                            if self.scanning_plugins {
                                "Scanning..."
                            } else {
                                "Rescan All Plugins"
                            },
                            &p,
                        )
                        .on_click(cx.listener(|view, _, _, cx| view.scan_plugins_async(cx))),
                    ),
            )
            .when(!s.vst_scan_paths.is_empty(), |d| {
                d.child(
                    div()
                        .text_size(px(TEXT_CAPTION))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_muted)
                        .child("Custom Folders"),
                )
                .child(custom_dirs_col)
            })
            .child(
                div()
                    .text_size(px(TEXT_CAPTION))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.text_muted)
                    .child("Standard System Folders"),
            )
            .child(default_dirs_col);

        // 4. Recordings Folder
        let rec_dir = self.recordings_dir().display().to_string();
        let recordings_card = settings_group("Recordings", &p).child(setting_row(
            "Recordings Folder",
            rec_dir,
            button("set-open-rec", Some(FOLDER), "Open Recordings Folder", &p)
                .on_click(cx.listener(|view, _, _, cx| view.open_recordings_folder(cx))),
            &p,
        ));

        // 5. Global Keybinds
        let core_actions: [(HotkeyAction, &str, &str); 6] = [
            (
                HotkeyAction::ToggleMicMute,
                "Toggle Mic Mute",
                "Mutes or unmutes your Microphone on Stream Mix",
            ),
            (
                HotkeyAction::CycleAudition,
                "Cycle Audition Mix",
                "Cycles headphone monitoring: My Mix -> Stream -> Both",
            ),
            (
                HotkeyAction::CycleDualOutput,
                "Cycle Dual Output",
                "Cycles speakers/headset output: IEM -> Speakers -> Both",
            ),
            (
                HotkeyAction::ToggleRecording,
                "Start / Stop Recording",
                "Starts or stops the WAV tape recorder immediately",
            ),
            (
                HotkeyAction::ToggleMiniMode,
                "Toggle Mini Mode",
                "Switches between compact Mini Mode and full studio",
            ),
            (
                HotkeyAction::ShowHideWindow,
                "Show / Hide AudTato",
                "Shows or hides AudTato from any fullscreen app",
            ),
        ];

        let render_keybind_row = |idx_tag: String,
                                  action: HotkeyAction,
                                  title: String,
                                  subtitle: String,
                                  cx: &mut Context<Self>| {
            let entry = s.keybinds.iter().find(|k| k.action == action);
            let bound = entry.is_some_and(|e| e.vk != 0);
            let recording = self.recording_hotkey == Some(action);
            let pill_text = if recording {
                "Press shortcut… (Esc to cancel)".to_owned()
            } else if let Some(e) = entry.filter(|e| e.vk != 0) {
                if e.label.trim().is_empty() {
                    format_hotkey_label(e.modifiers, e.vk)
                } else {
                    e.label.clone()
                }
            } else {
                "Click to Record".to_owned()
            };

            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .py(px(5.0))
                .px(px(10.0))
                .rounded(px(RADIUS_CONTROL))
                .bg(if recording {
                    alpha(p.accent, 0.08)
                } else {
                    p.bg_inset
                })
                .when(recording, |d| {
                    d.border_1().border_color(alpha(p.accent, 0.45))
                })
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .child(
                            div()
                                .truncate()
                                .text_size(px(TEXT_CONTROL))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_primary)
                                .child(title),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(TEXT_CAPTION))
                                .text_color(p.text_muted)
                                .child(subtitle),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .id(ElementId::Name(format!("set-hk-rec-{idx_tag}").into()))
                                .h(px(28.0))
                                .px(px(10.0))
                                .min_w(px(118.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(RADIUS_CONTROL))
                                .text_size(px(TEXT_CAPTION))
                                .font_family(MONO_FONT_FAMILY)
                                .font_features(tabular_nums())
                                .font_weight(if recording || bound {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .cursor_pointer()
                                .map(|d| {
                                    if recording {
                                        d.bg(alpha(p.accent, 0.18))
                                            .border_1()
                                            .border_color(p.accent)
                                            .text_color(p.text_accent)
                                    } else if bound {
                                        d.bg(p.bg_elevated)
                                            .text_color(p.text_primary)
                                            .hover(|st| st.bg(p.bg_hover))
                                    } else {
                                        d.bg(p.bg_inset).text_color(p.text_muted).hover(|st| {
                                            st.bg(p.bg_hover).text_color(p.text_secondary)
                                        })
                                    }
                                })
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.start_recording_hotkey(action, cx);
                                }))
                                .child(pill_text),
                        )
                        .when(bound, |d| {
                            d.child(
                                button(
                                    ElementId::Name(format!("set-hk-clr-{idx_tag}").into()),
                                    None,
                                    "Clear",
                                    &p,
                                )
                                .h(px(28.0))
                                .px(px(8.0))
                                .text_color(p.text_secondary)
                                .on_click(cx.listener(
                                    move |view, _, _, cx| {
                                        view.clear_hotkey(action, cx);
                                    },
                                )),
                            )
                        }),
                )
        };

        let mut keybinds_list = div().flex().flex_col().gap(px(5.0));
        for (idx, (action, title, subtitle)) in core_actions.into_iter().enumerate() {
            keybinds_list = keybinds_list.child(render_keybind_row(
                format!("core-{idx}"),
                action,
                title.to_owned(),
                subtitle.to_owned(),
                cx,
            ));
        }
        keybinds_list = keybinds_list.child(
            div()
                .pt(px(6.0))
                .pb(px(2.0))
                .text_size(px(TEXT_CAPTION))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_muted)
                .child("Soundboard Pads (1–6)"),
        );
        for pad_idx in 0u8..6 {
            let pad_sub = self
                .sound_pads
                .get(usize::from(pad_idx))
                .map(|pad| format!("Triggers \"{}\"", pad.name))
                .unwrap_or_else(|| "Unassigned soundboard slot".to_owned());
            keybinds_list = keybinds_list.child(render_keybind_row(
                format!("pad-{pad_idx}"),
                HotkeyAction::TriggerSoundPad(pad_idx),
                format!("Soundboard Pad {}", pad_idx + 1),
                pad_sub,
                cx,
            ));
        }

        let keybinds_card = div()
            .p(px(20.0))
            .rounded(px(RADIUS_CARD))
            .bg(p.bg_surface)
            .border_1()
            .border_color(p.border_subtle)
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(TEXT_CONTROL))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.text_primary)
                                    .child("Global Keybinds"),
                            )
                            .child(
                                div()
                                    .text_size(px(TEXT_CAPTION))
                                    .text_color(p.text_muted)
                                    .child("Click any pill to record a system-wide Windows shortcut (active even while gaming)"),
                            ),
                    )
                    .child(
                        button("set-hk-reset", Some(REFRESH), "Reset Defaults", &p)
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.reset_hotkeys_to_defaults(cx);
                            })),
                    ),
            )
            .child(keybinds_list);

        // 6. Appearance (17-theme grouped swatch gallery + accent pills) & Workspace
        let active_theme = s.effective_theme();
        let accent = s.accent_color;
        let make_theme_card = |theme: ThemeId, cx: &mut Context<Self>| {
            let selected = active_theme == theme;
            let preview = Palette::for_theme_and_accent(theme, accent);
            div()
                .id(ElementId::Name(format!("set-theme-{theme:?}").into()))
                .w(px(150.0))
                .p(px(10.0))
                .rounded(px(RADIUS_CONTROL + 2.0))
                .bg(if selected {
                    alpha(p.accent, 0.12)
                } else {
                    p.bg_inset
                })
                .border_1()
                .border_color(if selected { p.accent } else { p.border_subtle })
                .flex()
                .flex_col()
                .gap(px(8.0))
                .cursor_pointer()
                .hover(|st| {
                    st.bg(if selected {
                        alpha(p.accent, 0.16)
                    } else {
                        p.bg_hover
                    })
                })
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |view, _, _, cx| view.set_theme(theme, cx)))
                .child(
                    // 4-color live preview: canvas, card, accent, mint
                    div()
                        .w_full()
                        .h(px(30.0))
                        .px(px(8.0))
                        .rounded(px(7.0))
                        .bg(preview.bg_canvas)
                        .border_1()
                        .border_color(preview.border_subtle)
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .w(px(42.0))
                                .h(px(14.0))
                                .rounded(px(4.0))
                                .bg(preview.bg_surface)
                                .border_1()
                                .border_color(preview.border_subtle),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .child(
                                    div()
                                        .size(px(9.0))
                                        .rounded(px(RADIUS_PILL))
                                        .bg(preview.accent),
                                )
                                .child(
                                    div()
                                        .size(px(9.0))
                                        .rounded(px(RADIUS_PILL))
                                        .bg(preview.success),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            div()
                                .min_w(px(0.0))
                                .flex()
                                .flex_col()
                                .items_start()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(TEXT_CONTROL))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.text_primary)
                                        .child(theme.display_name()),
                                )
                                .child(
                                    div()
                                        .px(px(6.0))
                                        .rounded(px(RADIUS_PILL))
                                        .bg(preview.bg_canvas)
                                        .border_1()
                                        .border_color(preview.border_subtle)
                                        .text_size(px(9.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(preview.text_secondary)
                                        .child(if theme.is_dark() { "Dark" } else { "Light" }),
                                ),
                        )
                        .when(selected, |d| {
                            d.child(
                                div()
                                    .size(px(18.0))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(RADIUS_PILL))
                                    .bg(p.accent)
                                    .child(icon(CHECK, 11.0, ink_on(p.accent))),
                            )
                        }),
                )
        };

        let theme_gallery = THEME_GROUPS.into_iter().fold(
            div().flex().flex_col().gap(px(10.0)).child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(px(TEXT_CONTROL))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text_primary)
                            .child("Theme"),
                    )
                    .child(div().text_size(px(TEXT_CAPTION)).text_color(p.text_muted).child(
                        format!(
                            "{} curated themes, including Wave Charcoal, Catppuccin, and glare-free light modes",
                            ThemeId::ALL.len()
                        ),
                    )),
            ),
            |col, (group, themes)| {
                col.child(
                    div()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_muted)
                        .child(group.to_uppercase()),
                )
                .child(
                    themes
                        .iter()
                        .fold(div().flex().flex_wrap().gap(px(8.0)), |row, &theme| {
                            row.child(make_theme_card(theme, cx))
                        }),
                )
            },
        );

        let accent_pills = AccentColor::ALL.into_iter().fold(
            div().flex().flex_wrap().items_center().gap(px(8.0)),
            |row, choice| {
                let selected = accent == choice;
                let base = div()
                    .id(ElementId::Name(format!("set-accent-{choice:?}").into()))
                    .flex_none()
                    .h(px(26.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(RADIUS_PILL))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |view, _, _, cx| view.set_accent_color(choice, cx)));
                row.child(match choice.resolve_hex(active_theme.is_dark()) {
                    None => base
                        .px(px(10.0))
                        .bg(if selected {
                            alpha(p.accent, 0.14)
                        } else {
                            p.bg_inset
                        })
                        .border_1()
                        .border_color(if selected { p.accent } else { p.border_subtle })
                        .text_size(px(TEXT_CAPTION))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if selected { p.accent } else { p.text_secondary })
                        .hover(|st| st.bg(p.bg_hover))
                        .child(choice.display_name()),
                    Some(hex) => {
                        let swatch: gpui::Hsla = gpui::rgb(hex).into();
                        base.w(px(26.0))
                            .bg(swatch)
                            .border_2()
                            .border_color(if selected {
                                p.text_primary
                            } else {
                                p.border_subtle
                            })
                            .hover(|st| st.opacity(0.85))
                            .when(selected, |d| d.child(icon(CHECK, 12.0, ink_on(swatch))))
                    }
                })
            },
        );

        let to_wavelink: ViewAction = Rc::new(|v, cx| v.switch_to_wavelink_workspace(cx));
        let to_potato: ViewAction = Rc::new(|v, cx| v.switch_to_voicemeeter_workspace(cx));
        let apps_display = s.potato_apps_display;
        let to_inline_apps: ViewAction =
            Rc::new(|v, cx| v.set_potato_apps_display(PotatoAppsDisplay::InlineBay, cx));
        let to_compact_apps: ViewAction =
            Rc::new(|v, cx| v.set_potato_apps_display(PotatoAppsDisplay::CompactPill, cx));

        let appearance_card = settings_group("Appearance & Workspace", &p)
            .child(theme_gallery)
            .child(div().h(px(1.0)).w_full().bg(p.bg_subtle))
            .child(setting_row(
                "Accent Color",
                "Recolors buttons, sliders and highlights; Theme Default keeps each theme's own accent",
                accent_pills,
                &p,
            ))
            .child(div().h(px(1.0)).w_full().bg(p.bg_subtle))
            .child(setting_row(
                "Workspace Mode",
                "Wave Link is a calm borderless routing matrix; Potato is an isolated 6-strip studio console with A1-A5 / B1-B3 buses",
                segmented(
                    "set-mixer-layout",
                    vec![
                        ("Wave Link".into(), !vm, to_wavelink),
                        ("Potato".into(), vm, to_potato),
                    ],
                    &p,
                    cx,
                ),
                &p,
            ))
            .when(vm, |d| {
                d.child(setting_row(
                    "Virtual Strip Apps Display",
                    "Show per-app volume sliders inline in each Virtual strip, or use a compact Apps pill that opens the Apps Modal",
                    segmented(
                        "set-potato-apps-display",
                        vec![
                            (
                                "Inline Bay".into(),
                                apps_display == PotatoAppsDisplay::InlineBay,
                                to_inline_apps,
                            ),
                            (
                                "Compact Pill".into(),
                                apps_display == PotatoAppsDisplay::CompactPill,
                                to_compact_apps,
                            ),
                        ],
                        &p,
                        cx,
                    ),
                    &p,
                ))
            })
            .child(div().h(px(1.0)).w_full().bg(p.bg_subtle))
            .child(setting_row(
                "Setup Wizard",
                "Re-configure headphones/speakers, microphone setup, and Discord stream protection",
                button("set-rerun-wiz", Some(SPARKLES), "Re-run Setup Wizard", &p)
                    .on_click(cx.listener(|view, _, _, cx| view.open_onboarding(cx))),
                &p,
            ));

        page_scaffold(
            "settings-page",
            page_column()
                .child(header)
                .child(tab_bar)
                .when(tab.shows(SettingsTab::Appearance), |d| {
                    d.child(appearance_card)
                })
                .when(tab.shows(SettingsTab::Audio), |d| d.child(audio_card))
                .when(tab.shows(SettingsTab::PluginsAndImport), |d| {
                    d.child(self.render_backup_and_migration_card(&p, cx))
                        .child(vst_card)
                        .child(self.render_voicemeeter_import_card(&p, cx))
                })
                .when(tab.shows(SettingsTab::System), |d| d.child(startup_card))
                .when(tab.shows(SettingsTab::Keybinds), |d| d.child(keybinds_card))
                .when(tab.shows(SettingsTab::System), |d| {
                    d.child(recordings_card)
                        .child(self.render_updates_card(&p, cx))
                        .child(self.render_support_card(&p, cx))
                }),
        )
    }

    fn render_backup_and_migration_card(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let mut card = settings_group("Backup, Export & App Migration", p)
            .child(setting_row(
                "Export AudTato Backup (.json)",
                "Saves settings, mixer channels, workspaces, soundboard pads, and profiles into one portable file",
                button("set-backup-export", Some(DOWNLOAD), "Export Backup…", p)
                    .on_click(cx.listener(|view, _, _, cx| view.pick_and_export_backup(cx))),
                p,
            ))
            .child(setting_row(
                "Import Backup or Legacy Settings",
                "Accepts AudTato backups, standalone settings.json / state.json, or an AudLink / .audlink-data folder",
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        button("set-backup-import-file", Some(UPLOAD), "Import File…", p)
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.pick_and_import_backup(cx);
                            })),
                    )
                    .child(
                        button("set-backup-import-folder", Some(FOLDER), "Import Folder…", p)
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.pick_and_import_legacy_folder(cx);
                            })),
                    ),
                p,
            ));

        if !self.detected_legacy_installs.is_empty() {
            let mut rows = div().flex().flex_col().gap(px(6.0));
            for (idx, install) in self.detected_legacy_installs.iter().enumerate() {
                let mut summary_parts = Vec::new();
                if install.has_settings {
                    summary_parts.push("settings".to_owned());
                }
                if install.has_state {
                    summary_parts.push("mixer state".to_owned());
                }
                if install.has_workspaces {
                    summary_parts.push("workspaces".to_owned());
                }
                if install.profile_count > 0 {
                    summary_parts.push(format!("{} profile(s)", install.profile_count));
                }
                let details = if summary_parts.is_empty() {
                    install.data_dir.display().to_string()
                } else {
                    format!(
                        "{} · {}",
                        summary_parts.join(" · "),
                        install.data_dir.display()
                    )
                };
                let title = format!("{} Data", install.app_name);
                let button_label = format!("Import from {}", install.app_name);
                let install_clone = install.clone();
                rows = rows.child(
                    div()
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(px(RADIUS_CONTROL))
                        .bg(p.bg_inset)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex()
                                .flex_col()
                                .gap(px(1.0))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(TEXT_CONTROL))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(p.text_primary)
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(TEXT_CAPTION))
                                        .text_color(p.text_muted)
                                        .child(details),
                                ),
                        )
                        .child(
                            primary_button(
                                ElementId::Name(format!("set-legacy-import-{idx}").into()),
                                button_label,
                                p,
                            )
                            .on_click(cx.listener(
                                move |view, _, _, cx| {
                                    view.import_legacy_installation(install_clone.clone(), cx);
                                },
                            )),
                        ),
                );
            }
            card = card
                .child(div().h(px(1.0)).w_full().bg(p.bg_subtle))
                .child(
                    div()
                        .text_size(px(TEXT_CAPTION))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_muted)
                        .child("Detected Previous App Data (AudLink / Audiorist)"),
                )
                .child(rows);
        }
        card
    }

    fn render_voicemeeter_import_card(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let mut card = settings_group("Migration & Voicemeeter Import", p)
            .child(setting_row(
                "Voicemeeter Potato Preset (A1-A5 / B1-B3)",
                "Loads 6 console strips (3 Hardware + 3 Virtual) + A1-A5 hardware & B1-B3 virtual buses; backs up your current mix first",
                button(
                    "set-vm-potato",
                    Some(SLIDERS),
                    "Load Voicemeeter Potato (A1-A5 / B1-B3)",
                    p,
                )
                .on_click(cx.listener(|view, _, _, cx| {
                    view.apply_voicemeeter_potato_preset(cx);
                })),
                p,
            ))
            .child(setting_row(
                "Import Voicemeeter Banana / Potato (.xml)",
                "Imports strips, DSP, and extra buses (A2/A3/B2/A4/A5/B3) as Custom Mixes; backs up your current mix first",
                button(
                    "set-vm-import-browse",
                    Some(FOLDER),
                    "Import Voicemeeter (.xml)…",
                    p,
                )
                .on_click(cx.listener(|view, _, _, cx| view.pick_and_import_voicemeeter_xml(cx))),
                p,
            ))
            .child(setting_row(
                "Import Mic VST Chain",
                "Cantabile, Wave Link, Light Host or JSON list · adds matched plugins to your Mic",
                button("set-vst-chain-import", Some(FOLDER), "Import VST Chain…", p).on_click(
                    cx.listener(|view, _, _, cx| {
                        if let Some(id) = view.mic_or_first_channel_id() {
                            view.pick_and_import_vst_chain(id, cx);
                        }
                    }),
                ),
                p,
            ));

        if !self.detected_voicemeeter_xmls.is_empty() {
            let mut rows = div().flex().flex_col().gap(px(6.0));
            for (idx, path) in self.detected_voicemeeter_xmls.iter().enumerate() {
                let file_name = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Voicemeeter.xml")
                    .to_owned();
                let full_path = path.display().to_string();
                let import_path = path.clone();
                rows = rows.child(
                    div()
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(px(RADIUS_CONTROL))
                        .bg(p.bg_inset)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex()
                                .flex_col()
                                .gap(px(1.0))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(TEXT_CONTROL))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(p.text_primary)
                                        .child(file_name),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(TEXT_CAPTION))
                                        .text_color(p.text_muted)
                                        .child(full_path),
                                ),
                        )
                        .child(
                            button(
                                ElementId::Name(format!("set-vm-import-auto-{idx}").into()),
                                Some(SPARKLES),
                                "Import Now",
                                p,
                            )
                            .on_click(cx.listener(
                                move |view, _, _, cx| {
                                    view.import_voicemeeter_file(import_path.clone(), cx);
                                },
                            )),
                        ),
                );
            }
            card = card
                .child(div().h(px(1.0)).w_full().bg(p.bg_subtle))
                .child(
                    div()
                        .text_size(px(TEXT_CAPTION))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_muted)
                        .child("Detected Voicemeeter Configurations"),
                )
                .child(rows);
        }
        card
    }

    fn render_updates_card(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let checking = self.update_status == UpdateStatus::Checking;
        let status: Option<(String, String)> = match &self.update_status {
            UpdateStatus::Idle | UpdateStatus::Available(_) => None,
            UpdateStatus::Checking => Some((
                "Checking GitHub…".into(),
                "One request to the latest release".into(),
            )),
            UpdateStatus::UpToDate => Some((
                "You're up to date".into(),
                "No newer release on GitHub".into(),
            )),
            UpdateStatus::Installing => Some((
                "Downloading update…".into(),
                "Verifying SHA-256, then AudTato restarts".into(),
            )),
            UpdateStatus::Failed(err) => Some(("Update failed".into(), err.clone())),
        };
        let available = match &self.update_status {
            UpdateStatus::Available(rel) => Some(rel.clone()),
            _ => None,
        };

        settings_group("App Updates", p)
            .child(setting_row(
                format!(
                    "AudTato v{} · {}",
                    env!("CARGO_PKG_VERSION"),
                    current_install_mode().label()
                ),
                "Releases from github.com/Ry0x7/AudTato, verified by SHA-256 before install",
                button(
                    "set-check-update",
                    Some(REFRESH),
                    if checking {
                        "Checking…"
                    } else {
                        "Check for Updates"
                    },
                    p,
                )
                .on_click(cx.listener(|view, _, _, cx| view.check_for_updates(cx))),
                p,
            ))
            .child(setting_row(
                "Check for updates automatically on launch",
                "One check at startup; AudTato never polls in the background",
                switch(
                    "set-auto-update",
                    self.settings.auto_update,
                    p.accent,
                    p,
                    cx,
                    |view, cx| {
                        view.settings.auto_update = !view.settings.auto_update;
                        view.save_user_settings();
                        cx.notify();
                    },
                ),
                p,
            ))
            .when_some(status, |d, (title, subtitle)| {
                d.child(div().h(px(1.0)).w_full().bg(p.bg_subtle))
                    .child(setting_row(title, subtitle, div(), p))
            })
            .when_some(available, |d, rel| {
                let notes = if rel.notes_summary.is_empty() {
                    format!("{} is ready to install", rel.tag)
                } else {
                    rel.notes_summary
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .to_owned()
                };
                let url = rel.html_url.clone();
                d.child(div().h(px(1.0)).w_full().bg(p.bg_subtle))
                    .child(setting_row(
                        format!("v{} available", rel.version),
                        notes,
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                button("set-release-notes", Some(LINK), "Release Notes", p)
                                    .on_click(move |_, _, cx| cx.open_url(&url)),
                            )
                            .child(
                                primary_button("set-install-update", "Update & Restart", p)
                                    .on_click(
                                        cx.listener(|view, _, _, cx| view.install_update(cx)),
                                    ),
                            ),
                        p,
                    ))
            })
    }

    fn render_support_card(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let reminders_on = !self.settings.support_prompt.dismissed_forever;
        settings_group("Support & About", p)
            .child(setting_row(
                format!("AudTato v{} · MIT Open Source", env!("CARGO_PKG_VERSION")),
                "Free, standalone Rust + GPUI audio mixer with zero telemetry or hardware lock-in",
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        primary_button("set-github-sponsors", "GitHub Sponsors", p)
                            .on_click(cx.listener(|view, _, _, cx| view.open_github_sponsors(cx))),
                    )
                    .child(
                        button("set-kofi-support", Some(COFFEE), "Ko-fi", p)
                            .h(px(30.0))
                            .on_click(cx.listener(|view, _, _, cx| view.open_kofi(cx))),
                    ),
                p,
            ))
            .child(div().h(px(1.0)).w_full().bg(p.bg_subtle))
            .child(setting_row(
                "Occasional support reminders",
                "Show a quiet, dismissible support card after 3+ launches (never interrupts mixing)",
                switch(
                    "set-support-reminders",
                    reminders_on,
                    p.accent,
                    p,
                    cx,
                    |view, cx| {
                        let next = view.settings.support_prompt.dismissed_forever;
                        view.set_support_reminders_enabled(next, cx);
                    },
                ),
                p,
            ))
    }

    /// One background release check; the result lands in `update_status`.
    pub(crate) fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        if matches!(
            self.update_status,
            UpdateStatus::Checking | UpdateStatus::Installing
        ) {
            return;
        }
        self.update_status = UpdateStatus::Checking;
        cx.notify();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let outcome = bg
                .spawn(async move { check_for_update(env!("CARGO_PKG_VERSION")) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.update_status = match outcome {
                    Ok(UpdateCheckOutcome::UpdateAvailable(rel)) => UpdateStatus::Available(rel),
                    Ok(UpdateCheckOutcome::UpToDate { .. }) => UpdateStatus::UpToDate,
                    Err(err) => UpdateStatus::Failed(err.to_string()),
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// Persists everything, downloads + verifies off the UI thread, launches
    /// the installer / swap script, then quits so it can replace the exe.
    pub(crate) fn install_update(&mut self, cx: &mut Context<Self>) {
        let UpdateStatus::Available(rel) = &self.update_status else {
            return;
        };
        let rel = rel.clone();
        self.save_user_settings();
        flush_mixer_state(&self.service, &default_state_path());
        self.update_status = UpdateStatus::Installing;
        cx.notify();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let result = bg
                .spawn(async move { download_and_apply_update(&rel) })
                .await;
            let _ = this.update(cx, |view, cx| match result {
                Ok(_) => cx.quit(),
                Err(err) => {
                    view.update_status = UpdateStatus::Failed(err.to_string());
                    view.push_toast(format!("Update failed: {err}"), ToastKind::Error, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
