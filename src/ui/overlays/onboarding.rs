//! Seamless-transition 4-step Setup Wizard: Wave Link / Voicemeeter / Fresh path presets
//! (with 1-click Voicemeeter `.xml` import), physical-first Dual Output + Audiophile Mode,
//! general mic input mode + voice preset, Easy Discord / OBS MicFX on one VB-Cable, and review.

use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use gpui::assets::IconName;
use gpui::{
    div, ease_out_quint, prelude::*, px, Animation, AnimationExt, Context, Div, ElementId,
    FontWeight, IntoElement, MouseButton,
};
use tracing::warn;

use crate::audio::app_routing::{classify_virtual_sink, detect_virtual_sink_summary};
use crate::domain::models::{
    AudioDeviceInfo, AudioDirection, BananaBus, ChannelId, ChannelKind, CustomMixPatch,
    DualOutputMode, InputChannelMode, MixId, MixKind, MixerState, VoicePreset,
};
use crate::domain::service::MixerService;
use crate::system::settings::{MixerLayout, ThemeId, UserSettings};
use crate::system::state_store::{
    default_state_path, flush_mixer_state, load_workspace_snapshot, save_workspace_snapshot,
    MixerWorkspace,
};
use crate::ui::components::controls::{button, primary_button, segmented, switch, ViewAction};
use crate::ui::design::icons::{
    brand_mark, icon, AUDIOPHILE_WAVE, BROADCAST, CHECK, FOLDER, GLOBE, HEADPHONES, IEM_EARPHONE,
    MICROPHONE, REFRESH, SLIDERS, SPARKLES, SPEAKERS_DUAL, WAVE,
};
use crate::ui::design::theme::{alpha, modal_shadows, opaque, specular_top_rim, Palette};
use crate::ui::design::tokens::{RADIUS_CARD, RADIUS_CONTROL, RADIUS_PILL};
use crate::ui::design::typography::{TEXT_CAPTION, TEXT_CONTROL, TEXT_PAGE_TITLE};
use crate::ui::model::{device_display_name, UiMode};
use crate::ui::overlays::popovers::ToastKind;
use crate::ui::state::{clamp_scroll_y, MixerView};

/// Index of the final Review step.
const LAST_STEP: usize = 3;

/// Name of the auto-created Discord / OBS mic mix.
pub(crate) const MICFX_MIX_NAME: &str = "MicFX";

/// Mic channel extraction choices shown in Step 2 (universal `Stereo` default first).
pub(crate) const MIC_INPUT_MODES: [(&str, InputChannelMode); 3] = [
    ("Stereo (Default)", InputChannelMode::Stereo),
    ("Left Only (Ch 1)", InputChannelMode::MonoLeft),
    ("Right Only (Ch 2)", InputChannelMode::MonoRight),
];

/// 1-click voice presets shown in Step 2.
pub(crate) const VOICE_PRESETS: [(&str, VoicePreset); 6] = [
    ("Natural", VoicePreset::Natural),
    ("Auto-Level", VoicePreset::StudioAutoLevel),
    ("Podcast", VoicePreset::PodcastWarm),
    ("Broadcast", VoicePreset::Broadcast),
    ("Gaming Comms", VoicePreset::GamingComms),
    ("Quiet Room", VoicePreset::QuietRoom),
];

/// True when an endpoint is a virtual loopback / software cable rather than physical DAC/headphones/speakers.
pub(crate) fn is_virtual_endpoint(dev: &AudioDeviceInfo) -> bool {
    if classify_virtual_sink(dev).is_some() {
        return true;
    }
    let lower = dev.name.to_ascii_lowercase();
    lower.contains("vb-audio") || lower.contains("virtual audio") || lower.contains("cable output")
}

/// Splits devices into `(physical_first, virtual_endpoints)` preserving enumeration order within each group.
pub(crate) fn partition_physical_and_virtual(
    devices: &[AudioDeviceInfo],
) -> (Vec<AudioDeviceInfo>, Vec<AudioDeviceInfo>) {
    let mut physical = Vec::new();
    let mut virtuals = Vec::new();
    for dev in devices {
        if is_virtual_endpoint(dev) {
            virtuals.push(dev.clone());
        } else {
            physical.push(dev.clone());
        }
    }
    (physical, virtuals)
}

/// Finds (or creates) the `MicFX` virtual mix on `sink_id` and routes ONLY `mic_id` into it,
/// unrouting every other channel so Discord / OBS never hear game or music echo.
pub(crate) fn setup_micfx_mix(
    service: &MixerService,
    mic_id: ChannelId,
    sink_id: &str,
) -> crate::Result<MixId> {
    let existing = service
        .state_snapshot()
        .custom_mixes
        .into_iter()
        .find(|m| m.name.eq_ignore_ascii_case(MICFX_MIX_NAME));
    let mix_id = match existing {
        Some(mix) => {
            if mix.output_device_id.as_deref() != Some(sink_id) || mix.kind != MixKind::Virtual {
                service.update_mix(
                    mix.id,
                    CustomMixPatch {
                        kind: Some(MixKind::Virtual),
                        output_device_id: Some(sink_id.to_owned()),
                        ..Default::default()
                    },
                )?;
            }
            mix.id
        }
        None => {
            service
                .create_mix(MICFX_MIX_NAME, MixKind::Virtual, Some(sink_id.to_owned()))?
                .id
        }
    };
    for ch in service.state_snapshot().channels {
        if ch.id == mic_id {
            service.set_channel_mix_send(ch.id, mix_id, None, Some(false), Some(true))?;
        } else if ch
            .custom_sends
            .iter()
            .any(|s| s.mix_id == mix_id && s.routed)
        {
            service.set_channel_mix_send(ch.id, mix_id, None, None, Some(false))?;
        }
    }
    Ok(mix_id)
}

/// Where the user is coming from; picking one applies that path's preset defaults.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TransitionPath {
    WaveLink,
    Voicemeeter,
    #[default]
    Fresh,
}

impl TransitionPath {
    pub const ALL: [Self; 3] = [Self::WaveLink, Self::Voicemeeter, Self::Fresh];

    pub const fn title(self) -> &'static str {
        match self {
            Self::WaveLink => "Coming from Wave Link",
            Self::Voicemeeter => "Coming from Voicemeeter",
            Self::Fresh => "Fresh Setup",
        }
    }

    const fn blurb(self) -> &'static str {
        match self {
            Self::WaveLink => "Matrix mixer, Wave Charcoal theme and Easy Discord MicFX.",
            Self::Voicemeeter => {
                "Banana / Potato: Console strips, full DSP and 1-click .xml import."
            }
            Self::Fresh => "Pick your favorite mixer layout and configure outputs cleanly.",
        }
    }

    /// Theme applied on finish (Wave Link users land on the familiar Wave Charcoal).
    pub const fn theme(self) -> Option<ThemeId> {
        match self {
            Self::WaveLink => Some(ThemeId::WaveCharcoal),
            Self::Voicemeeter | Self::Fresh => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnboardingState {
    pub step: usize,
    pub path: TransitionPath,
    pub mixer_layout: MixerLayout,
    pub dual_output: bool,
    pub picking_secondary: bool,
    pub output_device_id: Option<String>,
    pub secondary_output_device_id: Option<String>,
    pub dual_output_mode: DualOutputMode,
    pub audiophile_mode: bool,
    pub mic_device_id: Option<String>,
    pub mic_input_mode: InputChannelMode,
    pub ui_mode: UiMode,
    pub voice_preset: VoicePreset,
    /// Auto-create the `MicFX` mix when a two-way loopback cable is detected.
    pub setup_micfx: bool,
    /// Load the canonical Voicemeeter Potato console layout (`A1`–`A5`, `B1`–`B3`) on finish.
    pub load_voicemeeter_potato: bool,
    /// Automatically separate running audio apps onto individual channels on finish.
    pub auto_separate_apps: bool,
}

impl OnboardingState {
    pub fn new(
        devices: &[AudioDeviceInfo],
        state: &MixerState,
        ui_mode: UiMode,
        settings: &UserSettings,
    ) -> Self {
        let outputs: Vec<AudioDeviceInfo> = devices
            .iter()
            .filter(|d| d.direction == AudioDirection::Output)
            .cloned()
            .collect();
        let (phys_out, _) = partition_physical_and_virtual(&outputs);

        let output_device_id = state.master.monitor.output_device_id.clone().or_else(|| {
            phys_out
                .iter()
                .find(|d| d.is_default)
                .or_else(|| phys_out.first())
                .or_else(|| outputs.iter().find(|d| d.is_default))
                .or_else(|| outputs.first())
                .map(|d| d.id.clone())
        });

        let secondary_output_device_id = settings
            .secondary_speakers_device_id
            .clone()
            .or_else(|| state.master.a2.output_device_id.clone())
            .filter(|id| !id.trim().is_empty() && Some(id) != output_device_id.as_ref())
            .or_else(|| {
                phys_out
                    .iter()
                    .find(|d| Some(&d.id) != output_device_id.as_ref())
                    .map(|d| d.id.clone())
            });

        let dual_output = settings
            .secondary_speakers_device_id
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());

        let inputs: Vec<AudioDeviceInfo> = devices
            .iter()
            .filter(|d| d.direction == AudioDirection::Input)
            .cloned()
            .collect();
        let (phys_in, _) = partition_physical_and_virtual(&inputs);

        let mic_ch = state.channels.iter().find(|c| c.kind == ChannelKind::Mic);
        let mic_device_id = mic_ch.and_then(|c| c.input_device_id.clone()).or_else(|| {
            phys_in
                .iter()
                .find(|d| d.is_default)
                .or_else(|| phys_in.first())
                .or_else(|| inputs.iter().find(|d| d.is_default))
                .or_else(|| inputs.first())
                .map(|d| d.id.clone())
        });
        let selected_mic_dev = mic_device_id
            .as_deref()
            .and_then(|id| inputs.iter().find(|d| d.id == id));
        let recommended_mode = crate::domain::models::recommended_mic_input_mode(
            selected_mic_dev.map(|d| d.name.as_str()),
            selected_mic_dev.map_or(2, |d| d.channels),
        );
        let mic_input_mode = mic_ch
            .filter(|c| c.input_mode != InputChannelMode::Stereo)
            .map_or(recommended_mode, |c| c.input_mode);

        Self {
            step: 0,
            path: TransitionPath::Fresh,
            mixer_layout: settings.effective_mixer_layout(),
            dual_output,
            picking_secondary: false,
            output_device_id,
            secondary_output_device_id,
            dual_output_mode: settings.dual_output_mode,
            audiophile_mode: settings.audiophile_mode,
            mic_device_id,
            mic_input_mode,
            ui_mode,
            voice_preset: mic_ch.map_or(VoicePreset::Natural, |c| c.simple_fx.preset),
            setup_micfx: true,
            load_voicemeeter_potato: false,
            auto_separate_apps: settings.auto_separate_apps_on_launch,
        }
    }

    /// Applies a transition path's preset defaults; Simple / Pro and layout stay editable after.
    pub fn select_path(&mut self, path: TransitionPath) {
        self.path = path;
        match path {
            TransitionPath::WaveLink => {
                self.mixer_layout = MixerLayout::Matrix;
                self.ui_mode = UiMode::Simple;
                self.setup_micfx = true;
                self.load_voicemeeter_potato = false;
            }
            TransitionPath::Voicemeeter => {
                self.mixer_layout = MixerLayout::Vertical;
                self.ui_mode = UiMode::Pro;
                self.dual_output = false;
                self.setup_micfx = false;
                self.load_voicemeeter_potato = true;
            }
            TransitionPath::Fresh => {
                self.load_voicemeeter_potato = false;
            }
        }
    }
}

fn seed_wavelink_workspace_if_missing(state_path: &Path, current: &MixerState) {
    if matches!(
        load_workspace_snapshot(state_path, MixerWorkspace::WaveLink),
        Ok(Some(_))
    ) {
        return;
    }
    let snap = if current.master.voicemeeter_mode {
        MixerState::default_studio().to_snapshot()
    } else {
        current.to_snapshot()
    };
    if let Err(err) = save_workspace_snapshot(state_path, MixerWorkspace::WaveLink, &snap) {
        warn!("could not seed initial Wave Link workspace snapshot: {err}");
    }
}

impl MixerView {
    pub(crate) fn open_onboarding(&mut self, cx: &mut Context<Self>) {
        self.popover = None;
        self.fx_sheet = None;
        self.sheet_nonce = self.sheet_nonce.wrapping_add(1);
        self.reset_wizard_scroll();
        self.onboarding = Some(OnboardingState::new(
            &self.devices,
            &self.state,
            self.prefs.ui_mode,
            &self.settings,
        ));
        self.sync_meter_visibility_flag();
        cx.notify();
    }

    pub(crate) fn skip_onboarding(&mut self, cx: &mut Context<Self>) {
        self.settings.onboarding_completed = true;
        self.save_user_settings();
        self.onboarding = None;
        self.sync_meter_visibility_flag();
        cx.notify();
    }

    fn update_wizard(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut OnboardingState)) {
        if let Some(w) = &mut self.onboarding {
            f(w);
            cx.notify();
        }
    }

    pub(crate) fn finish_onboarding(&mut self, cx: &mut Context<Self>) {
        let Some(wiz) = self.onboarding.take() else {
            return;
        };
        self.sync_meter_visibility_flag();
        self.settings.onboarding_completed = true;

        let state_path = default_state_path();
        let enable_vm_mode = wiz.path == TransitionPath::Voicemeeter
            || wiz.load_voicemeeter_potato
            || wiz.mixer_layout != MixerLayout::Matrix;
        let target_layout = if enable_vm_mode {
            MixerLayout::Vertical
        } else {
            MixerLayout::Matrix
        };

        if enable_vm_mode {
            seed_wavelink_workspace_if_missing(&state_path, &self.state);
        }

        if let Some(theme) = wiz.path.theme() {
            self.set_theme(theme, cx);
        }
        self.set_mixer_layout(target_layout, cx);

        if wiz.load_voicemeeter_potato {
            let res = self.service.apply_voicemeeter_potato_preset();
            self.commit(res, cx);
        }
        let vm_res = self.service.set_voicemeeter_mode(enable_vm_mode);
        if self.commit(vm_res, cx).is_some() {
            self.settings.voicemeeter_mode = enable_vm_mode;
        }
        self.set_ui_mode(
            if enable_vm_mode {
                UiMode::Pro
            } else {
                UiMode::Simple
            },
            cx,
        );

        self.set_bus_device(BananaBus::A1, wiz.output_device_id.clone(), cx);
        if !enable_vm_mode {
            if wiz.dual_output {
                let sec = wiz
                    .secondary_output_device_id
                    .filter(|id| Some(id) != wiz.output_device_id.as_ref());
                self.set_secondary_speakers_device(sec, cx);
                self.set_dual_output_mode(wiz.dual_output_mode, cx);
            } else {
                self.set_secondary_speakers_device(None, cx);
            }
        }

        let mut micfx_hint = None;
        let mic_id = self
            .state
            .channels
            .iter()
            .find(|c| c.kind == ChannelKind::Mic)
            .or_else(|| self.state.channels.first())
            .map(|c| c.id);
        if let Some(id) = mic_id {
            self.set_channel_input(id, wiz.mic_device_id, cx);
            self.set_channel_input_mode(id, wiz.mic_input_mode, cx);
            if self
                .channel(id)
                .is_some_and(|c| c.simple_fx.preset != wiz.voice_preset)
            {
                self.apply_voice_preset(id, wiz.voice_preset, cx);
            }
            let summary = detect_virtual_sink_summary(&self.devices);
            if let (false, true, Some((sink, _))) = (
                enable_vm_mode,
                wiz.setup_micfx,
                &summary.recommended_discord_output,
            ) {
                let res = setup_micfx_mix(&self.service, id, &sink.id);
                if self.commit(res, cx).is_some() {
                    micfx_hint = summary.discord_capture_hint();
                }
            }
        }

        if wiz.audiophile_mode != self.settings.audiophile_mode {
            self.set_audiophile_mode(wiz.audiophile_mode, cx);
        } else {
            self.save_user_settings();
        }
        flush_mixer_state(&self.service, &state_path);
        if !enable_vm_mode && wiz.auto_separate_apps {
            self.auto_separate_running_apps(cx);
        }
        let msg = match micfx_hint {
            Some(hint) => {
                format!("You're all set — in Discord / OBS pick \"{hint}\" as your Input Device.")
            }
            None => "You're all set — happy mixing.".to_owned(),
        };
        self.push_toast(msg, ToastKind::Success, cx);
    }

    pub(crate) fn render_onboarding(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let wiz = self.onboarding.as_ref()?;
        let p = self.palette();
        let dark = self.is_dark();

        let (step_icon, title, subtitle) = match wiz.step {
            0 => (
                WAVE,
                "Welcome to AudTato",
                "Coming from Wave Link or Voicemeeter? Pick your path and AudTato sets up the rest.",
            ),
            1 => (
                HEADPHONES,
                "Listening & Dual Output",
                "Pick your headphones / IEMs, optional desktop speakers and playback fidelity.",
            ),
            2 => (
                MICROPHONE,
                "Microphone & Discord MicFX",
                "Choose your mic, input mode, and voice preset, then send it to Discord or OBS.",
            ),
            _ => (
                CHECK,
                "Review & Start Mixing",
                "Everything at a glance. Change any of it later in Settings or Routing.",
            ),
        };

        let dots = (0..=LAST_STEP).fold(div().flex().items_center().gap(px(6.0)), |row, idx| {
            let current = idx == wiz.step;
            row.child(
                div()
                    .h(px(6.0))
                    .w(px(if current { 20.0 } else { 6.0 }))
                    .rounded(px(RADIUS_PILL))
                    .bg(if current { p.accent } else { p.bg_hover }),
            )
        });

        let header = div()
            .flex_none()
            .flex()
            .items_start()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(if wiz.step == 0 {
                        brand_mark(48.0, &p)
                    } else {
                        div()
                            .size(px(40.0))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(10.0))
                            .bg(alpha(p.accent, 0.16))
                            .child(icon(step_icon, 20.0, p.accent))
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(TEXT_PAGE_TITLE))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_size(px(TEXT_CONTROL))
                                    .text_color(p.text_secondary)
                                    .child(subtitle),
                            ),
                    ),
            )
            .child(dots);

        let body = match wiz.step {
            0 => self.wizard_step_path(wiz, &p, cx).into_any_element(),
            1 => self.wizard_step_listening(wiz, &p, cx).into_any_element(),
            2 => self.wizard_step_microphone(wiz, &p, cx).into_any_element(),
            _ => self.wizard_step_review(wiz, &p).into_any_element(),
        };

        let step = wiz.step;
        let footer = div()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .pt(px(12.0))
            .border_t_1()
            .border_color(p.border_subtle)
            .child(
                div()
                    .id("wiz-skip")
                    .px(px(6.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .text_size(px(TEXT_CONTROL))
                    .text_color(p.text_secondary)
                    .cursor_pointer()
                    .hover(|s| s.text_color(p.text_primary))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|v, _, _, cx| v.skip_onboarding(cx)))
                    .child("Skip setup"),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .when(step > 0, |d| {
                        d.child(button("wiz-back", None, "Back", &p).h(px(32.0)).on_click(
                            cx.listener(|v, _, _, cx| {
                                v.reset_wizard_scroll();
                                v.update_wizard(cx, |w| w.step = w.step.saturating_sub(1));
                            }),
                        ))
                    })
                    .child(if step < LAST_STEP {
                        primary_button("wiz-next", "Continue", &p).on_click(cx.listener(
                            |v, _, _, cx| {
                                v.reset_wizard_scroll();
                                v.update_wizard(cx, |w| w.step = (w.step + 1).min(LAST_STEP));
                            },
                        ))
                    } else {
                        primary_button("wiz-finish", "Start Mixing", &p)
                            .on_click(cx.listener(|v, _, _, cx| v.finish_onboarding(cx)))
                    }),
            );

        Some(
            div()
                .id("onboarding-layer")
                .absolute()
                .inset_0()
                .child(
                    div()
                        .id("onboarding-backdrop")
                        .absolute()
                        .inset_0()
                        .bg(p.scrim)
                        .occlude()
                        .on_scroll(|_, _, cx| cx.stop_propagation()),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .id("onboarding-card")
                                .w(px(640.0))
                                .max_h(px(660.0))
                                .overflow_hidden()
                                .rounded(px(14.0))
                                .bg(opaque(p.bg_surface))
                                .border_1()
                                .border_color(p.border_subtle)
                                .shadow(modal_shadows(dark))
                                .flex()
                                .flex_col()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(
                                    div()
                                        .flex_none()
                                        .h(px(1.0))
                                        .w_full()
                                        .bg(specular_top_rim(dark)),
                                )
                                .child(
                                    // Bounded by the card's max_h so the footer stays
                                    // visible; only the body scrolls when a step grows.
                                    div()
                                        .w_full()
                                        .flex_1()
                                        .min_h(px(0.0))
                                        .p(px(22.0))
                                        .flex()
                                        .flex_col()
                                        .gap(px(16.0))
                                        .child(header)
                                        .child(
                                            div()
                                                .id("wiz-body")
                                                .flex_1()
                                                .min_h(px(0.0))
                                                .overflow_y_scroll()
                                                .child(body),
                                        )
                                        .child(footer),
                                )
                                .with_animation(
                                    ElementId::Name(
                                        format!("wiz-anim-{}", self.sheet_nonce).into(),
                                    ),
                                    Animation::new(Duration::from_millis(190))
                                        .with_easing(ease_out_quint()),
                                    |el, delta| el.opacity(0.25 + 0.75 * delta),
                                ),
                        ),
                ),
        )
    }

    /// Step 0: Wave Link / Voicemeeter / Fresh path cards plus that path's quick options.
    fn wizard_step_path(&self, wiz: &OnboardingState, p: &Palette, cx: &mut Context<Self>) -> Div {
        let mut cards = div().flex_none().flex().gap(px(10.0));
        for path in TransitionPath::ALL {
            cards = cards.child(
                choice_card(
                    ElementId::Name(format!("wiz-path-{path:?}").into()),
                    path.title(),
                    path.blurb(),
                    wiz.path == path,
                    p,
                )
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.update_wizard(cx, |w| w.select_path(path));
                })),
            );
        }

        let mut options = div().flex_none().flex().flex_col().gap(px(10.0));
        match wiz.path {
            TransitionPath::WaveLink => {
                options = options
                    .child(note(
                        SPARKLES,
                        "Familiar on day one: Matrix mixer + Wave Charcoal theme, and your mic is auto-wired to Discord / OBS when a loopback cable is present.",
                        p,
                    ))
                    .child(labeled_row(
                        "Auto-separate running apps on finish",
                        Some("Assigns active apps (Discord, Spotify, Browser, Games) to separate channels."),
                        switch(
                            "wiz-auto-sep-sw",
                            wiz.auto_separate_apps,
                            p.accent,
                            p,
                            cx,
                            |v, cx| {
                                v.update_wizard(cx, |w| {
                                    w.auto_separate_apps = !w.auto_separate_apps;
                                });
                            },
                        ),
                        p,
                    ));
            }
            TransitionPath::Voicemeeter => {
                let mut imports = div().flex().flex_wrap().gap(px(8.0));
                for (idx, path) in self.detected_voicemeeter_xmls.iter().enumerate() {
                    let name = path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Voicemeeter.xml")
                        .to_owned();
                    let import_path = path.clone();
                    imports = imports.child(
                        button(
                            ElementId::Name(format!("wiz-vm-import-{idx}").into()),
                            Some(SPARKLES),
                            format!("Import {name}"),
                            p,
                        )
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.import_voicemeeter_file(import_path.clone(), cx);
                        })),
                    );
                }
                imports = imports.child(
                    button("wiz-vm-browse", Some(FOLDER), "Browse Voicemeeter .xml…", p)
                        .on_click(cx.listener(|v, _, _, cx| v.pick_and_import_voicemeeter_xml(cx))),
                );
                options = options
                    .child(note(
                        SLIDERS,
                        "1-screen Potato console with 3 Hardware + 3 Virtual strips and A1–A5 / B1–B3 buses. Load Potato directly or import your .xml.",
                        p,
                    ))
                    .child(labeled_row(
                        "Load Voicemeeter Potato Layout (A1-A5 / B1-B3)",
                        Some("6 console strips (3 Hardware + 3 Virtual) with independent A1-A5 & B1-B3 buses."),
                        switch(
                            "wiz-vm-potato-sw",
                            wiz.load_voicemeeter_potato,
                            p.accent,
                            p,
                            cx,
                            |v, cx| {
                                v.update_wizard(cx, |w| {
                                    w.load_voicemeeter_potato = !w.load_voicemeeter_potato;
                                });
                            },
                        ),
                        p,
                    ))
                    .child(imports);
            }
            TransitionPath::Fresh => {
                let layout_act = |layout: MixerLayout| -> ViewAction {
                    Rc::new(move |v, cx| v.update_wizard(cx, |w| w.mixer_layout = layout))
                };
                options = options.child(labeled_row(
                    "Workspace Mode",
                    Some("Wave Link shows every channel against every mix; Potato uses a 1-screen 8-bus console."),
                    segmented(
                        "wiz-layout",
                        vec![
                            (
                                "Wave Link".into(),
                                wiz.mixer_layout == MixerLayout::Matrix,
                                layout_act(MixerLayout::Matrix),
                            ),
                            (
                                "Potato".into(),
                                wiz.mixer_layout != MixerLayout::Matrix,
                                layout_act(MixerLayout::Vertical),
                            ),
                        ],
                        p,
                        cx,
                    ),
                    p,
                ));
            }
        }

        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(cards)
            .child(options)
    }

    /// Step 1: Single Output vs Headset/IEM + Speakers (IEM | Speakers | Both), physical-first list,
    /// Audiophile Mode card.
    fn wizard_step_listening(
        &self,
        wiz: &OnboardingState,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let outputs = self.devices_in(AudioDirection::Output);
        let (physical, virtuals) = partition_physical_and_virtual(&outputs);

        let single_act: ViewAction = Rc::new(|v, cx| {
            if let Some(w) = &mut v.onboarding {
                w.dual_output = false;
                w.picking_secondary = false;
                cx.notify();
            }
        });
        let dual_act: ViewAction = Rc::new(|v, cx| {
            if let Some(w) = &mut v.onboarding {
                w.dual_output = true;
                cx.notify();
            }
        });

        let mode_row = labeled_row(
            "Output Setup",
            None,
            segmented(
                "wiz-out-mode",
                vec![
                    ("Single Output".into(), !wiz.dual_output, single_act),
                    ("Headset / IEM + Speakers".into(), wiz.dual_output, dual_act),
                ],
                p,
                cx,
            ),
            p,
        );

        let listen_act = |mode: DualOutputMode| -> ViewAction {
            Rc::new(move |v, cx| v.update_wizard(cx, |w| w.dual_output_mode = mode))
        };
        let listen_row = wiz.dual_output.then(|| {
            labeled_row(
                "Listen On",
                Some("Switch anytime with Ctrl+Shift+O or in Settings."),
                segmented(
                    "wiz-dual-mode",
                    vec![
                        (
                            "IEM".into(),
                            wiz.dual_output_mode == DualOutputMode::Primary,
                            listen_act(DualOutputMode::Primary),
                        ),
                        (
                            "Speakers".into(),
                            wiz.dual_output_mode == DualOutputMode::Secondary,
                            listen_act(DualOutputMode::Secondary),
                        ),
                        (
                            "Both".into(),
                            wiz.dual_output_mode == DualOutputMode::Both,
                            listen_act(DualOutputMode::Both),
                        ),
                    ],
                    p,
                    cx,
                ),
                p,
            )
        });

        // When Dual Output is active, show 2 clickable slot summary pills (Primary Headset/IEM | Secondary Speakers)
        let dual_slots = wiz.dual_output.then(|| {
            let primary_name =
                device_display_name(wiz.output_device_id.as_deref(), &outputs, "System Default");
            let secondary_name = device_display_name(
                wiz.secondary_output_device_id.as_deref(),
                &outputs,
                "Pick Speakers below",
            );
            let slot_pill = |id: &'static str,
                             glyph: IconName,
                             label: &'static str,
                             chosen: String,
                             active: bool| {
                div()
                    .id(id)
                    .flex_1()
                    .min_w(px(0.0))
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(RADIUS_CONTROL))
                    .bg(if active {
                        alpha(p.accent, 0.14)
                    } else {
                        p.bg_inset
                    })
                    .border_1()
                    .border_color(if active { p.accent } else { p.border_subtle })
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(icon(
                        glyph,
                        15.0,
                        if active { p.accent } else { p.text_secondary },
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if active { p.accent } else { p.text_muted })
                                    .child(label),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(TEXT_CONTROL))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(p.text_primary)
                                    .child(chosen),
                            ),
                    )
            };

            div()
                .flex_none()
                .flex()
                .gap(px(8.0))
                .child(
                    slot_pill(
                        "wiz-slot-pri",
                        IEM_EARPHONE,
                        "1. Primary · Headset / IEM",
                        primary_name,
                        !wiz.picking_secondary,
                    )
                    .on_click(cx.listener(|v, _, _, cx| {
                        if let Some(w) = &mut v.onboarding {
                            w.picking_secondary = false;
                            cx.notify();
                        }
                    })),
                )
                .child(
                    slot_pill(
                        "wiz-slot-sec",
                        SPEAKERS_DUAL,
                        "2. Secondary · Speakers",
                        secondary_name,
                        wiz.picking_secondary,
                    )
                    .on_click(cx.listener(|v, _, _, cx| {
                        if let Some(w) = &mut v.onboarding {
                            w.picking_secondary = true;
                            cx.notify();
                        }
                    })),
                )
        });

        let picking_sec = wiz.dual_output && wiz.picking_secondary;
        let active_target_id = if picking_sec {
            wiz.secondary_output_device_id.as_deref()
        } else {
            wiz.output_device_id.as_deref()
        };
        let row_icon = if picking_sec {
            SPEAKERS_DUAL
        } else if wiz.dual_output {
            IEM_EARPHONE
        } else {
            HEADPHONES
        };

        let mut list = div()
            .id("wiz-out-list")
            .w_full()
            .max_h(px(if wiz.dual_output { 190.0 } else { 250.0 }))
            .overflow_y_scroll()
            .track_scroll(&self.wizard_scroll)
            .on_scroll(cx.listener(|view, _, _, cx| {
                clamp_scroll_y(&view.wizard_scroll);
                cx.stop_propagation();
            }))
            .pr(px(4.0))
            .flex()
            .flex_col()
            .gap(px(6.0));

        if !picking_sec {
            list = list.child(
                device_option_row(
                    "wiz-out-default",
                    row_icon,
                    "System Default Output",
                    Some("Follows your Windows default playback device"),
                    active_target_id.is_none(),
                    p,
                )
                .on_click(cx.listener(|v, _, _, cx| {
                    if let Some(w) = &mut v.onboarding {
                        w.output_device_id = None;
                        cx.notify();
                    }
                })),
            );
        }

        if !physical.is_empty() {
            list = list.child(section_label("Physical Headphones, DACs & Speakers", p));
            for (idx, dev) in physical.iter().enumerate() {
                let dev_id = dev.id.clone();
                let selected = active_target_id == Some(dev_id.as_str());
                let meta = if dev.is_default {
                    Some("Windows default · Physical")
                } else {
                    Some("Physical output")
                };
                list = list.child(
                    device_option_row(
                        ElementId::Name(format!("wiz-phys-out-{idx}").into()),
                        row_icon,
                        dev.name.clone(),
                        meta,
                        selected,
                        p,
                    )
                    .on_click(cx.listener(move |v, _, _, cx| {
                        if let Some(w) = &mut v.onboarding {
                            if w.dual_output && w.picking_secondary {
                                w.secondary_output_device_id = Some(dev_id.clone());
                            } else {
                                w.output_device_id = Some(dev_id.clone());
                            }
                            cx.notify();
                        }
                    })),
                );
            }
        }

        if !virtuals.is_empty() {
            list = list.child(section_label("Virtual Endpoints", p));
            for (idx, dev) in virtuals.iter().enumerate() {
                let dev_id = dev.id.clone();
                let selected = active_target_id == Some(dev_id.as_str());
                list = list.child(
                    device_option_row(
                        ElementId::Name(format!("wiz-virt-out-{idx}").into()),
                        row_icon,
                        dev.name.clone(),
                        Some("Virtual loopback endpoint"),
                        selected,
                        p,
                    )
                    .on_click(cx.listener(move |v, _, _, cx| {
                        if let Some(w) = &mut v.onboarding {
                            if w.dual_output && w.picking_secondary {
                                w.secondary_output_device_id = Some(dev_id.clone());
                            } else {
                                w.output_device_id = Some(dev_id.clone());
                            }
                            cx.notify();
                        }
                    })),
                );
            }
        }

        let audiophile_card = div()
            .flex_none()
            .p(px(12.0))
            .rounded(px(RADIUS_CARD))
            .bg(if wiz.audiophile_mode {
                alpha(p.success, 0.10)
            } else {
                p.bg_elevated
            })
            .border_1()
            .border_color(if wiz.audiophile_mode {
                alpha(p.success, 0.45)
            } else {
                p.border_subtle
            })
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(
                div()
                    .size(px(30.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(RADIUS_CONTROL))
                    .bg(alpha(p.success, 0.16))
                    .child(icon(AUDIOPHILE_WAVE, 16.0, p.success)),
            )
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
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text_primary)
                            .child("Audiophile Mode"),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_CAPTION))
                            .text_color(p.text_secondary)
                            .child("Bit-transparent 0 dB listening: bypasses coloration on music/listening channels, prefers 48/96 kHz low-jitter playback & optional Exclusive WASAPI"),
                    ),
            )
            .child(switch(
                "wiz-audiophile-sw",
                wiz.audiophile_mode,
                p.success,
                p,
                cx,
                |v, cx| {
                    if let Some(w) = &mut v.onboarding {
                        w.audiophile_mode = !w.audiophile_mode;
                        cx.notify();
                    }
                },
            ));

        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(mode_row)
            .children(dual_slots)
            .children(listen_row)
            .child(list)
            .child(audiophile_card)
    }

    /// Step 2: physical-first mic, XLR input channel, voice preset and Easy Discord / OBS MicFX.
    fn wizard_step_microphone(
        &self,
        wiz: &OnboardingState,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let inputs = self.devices_in(AudioDirection::Input);
        let (physical, virtuals) = partition_physical_and_virtual(&inputs);

        let mut mic_list = div()
            .id("wiz-mic-list")
            .w_full()
            .max_h(px(170.0))
            .overflow_y_scroll()
            .track_scroll(&self.wizard_scroll)
            .on_scroll(cx.listener(|view, _, _, cx| {
                clamp_scroll_y(&view.wizard_scroll);
                cx.stop_propagation();
            }))
            .pr(px(4.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                device_option_row(
                    "wiz-mic-default",
                    MICROPHONE,
                    "System Default Microphone",
                    Some("Follows your Windows default recording device"),
                    wiz.mic_device_id.is_none(),
                    p,
                )
                .on_click(cx.listener(|v, _, _, cx| {
                    if let Some(w) = &mut v.onboarding {
                        w.mic_device_id = None;
                        w.mic_input_mode = InputChannelMode::Stereo;
                        cx.notify();
                    }
                })),
            );

        if !physical.is_empty() {
            mic_list = mic_list.child(section_label("Physical Microphones & Audio Interfaces", p));
            for (idx, dev) in physical.iter().enumerate() {
                let dev_id = dev.id.clone();
                let dev_name = dev.name.clone();
                let dev_ch = dev.channels;
                let selected = wiz.mic_device_id.as_deref() == Some(dev_id.as_str());
                let meta = if dev.is_default {
                    Some("Windows default · Physical")
                } else {
                    Some("Physical input")
                };
                mic_list = mic_list.child(
                    device_option_row(
                        ElementId::Name(format!("wiz-phys-mic-{idx}").into()),
                        MICROPHONE,
                        dev.name.clone(),
                        meta,
                        selected,
                        p,
                    )
                    .on_click(cx.listener(move |v, _, _, cx| {
                        if let Some(w) = &mut v.onboarding {
                            w.mic_device_id = Some(dev_id.clone());
                            w.mic_input_mode = crate::domain::models::recommended_mic_input_mode(
                                Some(&dev_name),
                                dev_ch,
                            );
                            cx.notify();
                        }
                    })),
                );
            }
        }

        if !virtuals.is_empty() {
            mic_list = mic_list.child(section_label("Virtual Endpoints", p));
            for (idx, dev) in virtuals.iter().enumerate() {
                let dev_id = dev.id.clone();
                let dev_name = dev.name.clone();
                let dev_ch = dev.channels;
                let selected = wiz.mic_device_id.as_deref() == Some(dev_id.as_str());
                mic_list = mic_list.child(
                    device_option_row(
                        ElementId::Name(format!("wiz-virt-mic-{idx}").into()),
                        MICROPHONE,
                        dev.name.clone(),
                        Some("Virtual input"),
                        selected,
                        p,
                    )
                    .on_click(cx.listener(move |v, _, _, cx| {
                        if let Some(w) = &mut v.onboarding {
                            w.mic_device_id = Some(dev_id.clone());
                            w.mic_input_mode = crate::domain::models::recommended_mic_input_mode(
                                Some(&dev_name),
                                dev_ch,
                            );
                            cx.notify();
                        }
                    })),
                );
            }
        }

        let xlr_act = |mode: InputChannelMode| -> ViewAction {
            Rc::new(move |v, cx| v.update_wizard(cx, |w| w.mic_input_mode = mode))
        };
        let xlr_row = labeled_row(
            "Mic Input Mode",
            Some("Stereo fits headset/USB/laptop mics; Left/Right isolates a 2-ch interface jack."),
            segmented(
                "wiz-xlr-mode",
                MIC_INPUT_MODES
                    .into_iter()
                    .map(|(label, mode)| (label.into(), wiz.mic_input_mode == mode, xlr_act(mode)))
                    .collect(),
                p,
                cx,
            ),
            p,
        );

        let preset_act = |preset: VoicePreset| -> ViewAction {
            Rc::new(move |v, cx| v.update_wizard(cx, |w| w.voice_preset = preset))
        };
        let preset_row = labeled_row(
            "Voice Preset",
            None,
            segmented(
                "wiz-voice-preset",
                VOICE_PRESETS
                    .into_iter()
                    .map(|(label, preset)| {
                        (label.into(), wiz.voice_preset == preset, preset_act(preset))
                    })
                    .collect(),
                p,
                cx,
            ),
            p,
        );

        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(mic_list)
            .child(xlr_row)
            .child(preset_row)
            .child(labeled_row(
                "Mic VST Chain",
                Some("Bring plugins over from Cantabile, Wave Link or Light Host."),
                button(
                    "wiz-import-vst-chain",
                    Some(FOLDER),
                    "Import Mic VST Chain…",
                    p,
                )
                .on_click(cx.listener(|view, _, _, cx| {
                    if let Some(id) = view.mic_or_first_channel_id() {
                        view.pick_and_import_vst_chain(id, cx);
                    }
                })),
                p,
            ))
            .child(self.wizard_micfx_card(wiz, p, cx))
    }

    /// Easy Discord / OBS MicFX: opt-in wiring when a two-way cable exists, otherwise a
    /// 1-click VB-Cable download + in-wizard Refresh Devices.
    fn wizard_micfx_card(&self, wiz: &OnboardingState, p: &Palette, cx: &mut Context<Self>) -> Div {
        let summary = detect_virtual_sink_summary(&self.devices);
        let card = div()
            .flex_none()
            .p(px(12.0))
            .rounded(px(RADIUS_CARD))
            .bg(p.bg_elevated)
            .border_1()
            .border_color(p.border_subtle)
            .flex()
            .flex_col()
            .gap(px(6.0));
        let title = |text: &'static str| {
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(icon(BROADCAST, 15.0, p.accent))
                .child(
                    div()
                        .text_size(px(TEXT_CONTROL))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_primary)
                        .child(text),
                )
        };
        let caption = |text: String| {
            div()
                .text_size(px(TEXT_CAPTION))
                .text_color(p.text_secondary)
                .child(text)
        };

        match &summary.recommended_discord_output {
            Some((sink, _)) => {
                let hint = summary
                    .discord_capture_hint()
                    .unwrap_or_else(|| sink.name.clone());
                card.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(title("Auto-create MicFX mix for Discord / OBS"))
                        .child(switch(
                            "wiz-micfx-sw",
                            wiz.setup_micfx,
                            p.accent,
                            p,
                            cx,
                            |v, cx| v.update_wizard(cx, |w| w.setup_micfx = !w.setup_micfx),
                        )),
                )
                .when(wiz.setup_micfx, |d| {
                    d.child(caption(format!("1. AudTato MicFX → {}", sink.name)))
                        .child(caption(format!("2. Discord Input Device → {hint}")))
                })
                .child(
                    div()
                        .text_size(px(TEXT_CAPTION))
                        .text_color(p.text_muted)
                        .child("1 VB-Cable is all you need — playback apps use Windows Process Loopback. Only your mic goes to MicFX, so friends never hear echo."),
                )
            }
            None => {
                let elgato = self.devices.iter().any(|d| d.is_elgato_virtual);
                card.child(title("Easy Discord / OBS MicFX"))
                    .child(caption(
                        "No two-way loopback cable found yet. Install the free VB-Cable, then click Refresh Devices — 1 VB-Cable is all you need."
                            .to_owned(),
                    ))
                    .when(elgato, |d| {
                        d.child(caption(
                            "Elgato Virtual Audio endpoints are one-way without Wave Link running, so they can't carry MicFX."
                                .to_owned(),
                        ))
                    })
                    .child(
                        div()
                            .pt(px(2.0))
                            .flex()
                            .flex_wrap()
                            .gap(px(8.0))
                            .child(
                                button(
                                    "wiz-get-vbcable",
                                    Some(GLOBE),
                                    "Get Free VB-Cable (0% CPU, WHQL)",
                                    p,
                                )
                                .on_click(cx.listener(|v, _, _, cx| v.open_vb_cable_page(cx))),
                            )
                            .child(
                                button("wiz-refresh-dev", Some(REFRESH), "Refresh Devices", p)
                                    .on_click(cx.listener(|v, _, _, cx| v.refresh_devices(cx))),
                            ),
                    )
            }
        }
    }

    /// Step 3: one-glance summary of every choice before `Start Mixing`.
    fn wizard_step_review(&self, wiz: &OnboardingState, p: &Palette) -> Div {
        let outputs = self.devices_in(AudioDirection::Output);
        let inputs = self.devices_in(AudioDirection::Input);

        let path = match wiz.path {
            TransitionPath::WaveLink => {
                let mut summary = "Wave Link · Wave Charcoal theme".to_owned();
                if wiz.auto_separate_apps {
                    summary.push_str(" · Auto-Separate Apps");
                }
                summary
            }
            TransitionPath::Voicemeeter => {
                let mut summary = "Voicemeeter Potato · 1-screen Console".to_owned();
                if wiz.load_voicemeeter_potato {
                    summary.push_str(" · A1-A5 / B1-B3");
                }
                summary
            }
            TransitionPath::Fresh => format!(
                "Fresh · {}",
                if wiz.mixer_layout == MixerLayout::Matrix {
                    "Wave Link"
                } else {
                    "Potato"
                }
            ),
        };

        let primary =
            device_display_name(wiz.output_device_id.as_deref(), &outputs, "System Default");
        let mut out = if wiz.dual_output {
            let secondary = device_display_name(
                wiz.secondary_output_device_id.as_deref(),
                &outputs,
                "No speakers picked",
            );
            let listen = match wiz.dual_output_mode {
                DualOutputMode::Primary => "IEM",
                DualOutputMode::Secondary => "Speakers",
                DualOutputMode::Both => "Both",
            };
            format!("{primary} + {secondary} · listening on {listen}")
        } else {
            primary
        };
        if wiz.audiophile_mode {
            out.push_str(" · Audiophile");
        }

        let mic = format!(
            "{} · {} · {}",
            device_display_name(wiz.mic_device_id.as_deref(), &inputs, "System Default"),
            MIC_INPUT_MODES
                .iter()
                .find(|(_, m)| *m == wiz.mic_input_mode)
                .map_or("Mono Sum", |(l, _)| *l),
            VOICE_PRESETS
                .iter()
                .find(|(_, v)| *v == wiz.voice_preset)
                .map_or("Custom", |(l, _)| *l),
        );

        let summary = detect_virtual_sink_summary(&self.devices);
        let micfx = match (&summary.recommended_discord_output, wiz.setup_micfx) {
            (Some((sink, _)), true) => format!(
                "MicFX → {} · Discord input: {}",
                sink.name,
                summary
                    .discord_capture_hint()
                    .unwrap_or_else(|| sink.name.clone())
            ),
            (Some(_), false) => "Off — set it up anytime from Routing".to_owned(),
            (None, _) => "Not set up — no loopback cable (get VB-Cable from Routing)".to_owned(),
        };

        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(review_row(WAVE, "Transition Path", path, p))
            .child(review_row(SPEAKERS_DUAL, "Outputs", out, p))
            .child(review_row(MICROPHONE, "Microphone", mic, p))
            .child(review_row(BROADCAST, "Discord MicFX", micfx, p))
    }
}

/// Bold label (+ optional caption) on the left, a control on the right.
fn labeled_row(
    label: &'static str,
    caption: Option<&'static str>,
    control: impl IntoElement,
    p: &Palette,
) -> Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap(px(1.0))
                .child(
                    div()
                        .text_size(px(TEXT_CONTROL))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_secondary)
                        .child(label),
                )
                .when_some(caption, |d, c| {
                    d.child(div().text_size(px(10.5)).text_color(p.text_muted).child(c))
                }),
        )
        .child(control)
}

/// Tinted one-line explainer with a leading glyph.
fn note(glyph: IconName, text: &'static str, p: &Palette) -> Div {
    div()
        .flex_none()
        .px(px(12.0))
        .py(px(9.0))
        .rounded(px(RADIUS_CONTROL))
        .bg(alpha(p.accent, 0.08))
        .flex()
        .items_center()
        .gap(px(10.0))
        .child(icon(glyph, 15.0, p.accent))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(TEXT_CAPTION))
                .text_color(p.text_secondary)
                .child(text),
        )
}

/// Review summary line: glyph badge, label, chosen value.
fn review_row(glyph: IconName, label: &'static str, value: String, p: &Palette) -> Div {
    div()
        .flex_none()
        .px(px(12.0))
        .py(px(10.0))
        .rounded(px(RADIUS_CARD))
        .bg(p.bg_elevated)
        .border_1()
        .border_color(p.border_subtle)
        .flex()
        .items_center()
        .gap(px(12.0))
        .child(
            div()
                .size(px(30.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(RADIUS_CONTROL))
                .bg(alpha(p.accent, 0.14))
                .child(icon(glyph, 15.0, p.accent)),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap(px(1.0))
                .child(
                    div()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_muted)
                        .child(label),
                )
                .child(
                    div()
                        .text_size(px(TEXT_CONTROL))
                        .text_color(p.text_primary)
                        .child(value),
                ),
        )
}

fn section_label(text: &'static str, p: &Palette) -> Div {
    div()
        .flex_none()
        .pt(px(4.0))
        .px(px(4.0))
        .text_size(px(10.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.text_muted)
        .child(text)
}

fn device_option_row(
    id: impl Into<ElementId>,
    leading: IconName,
    name: impl Into<gpui::SharedString>,
    meta: Option<&'static str>,
    selected: bool,
    p: &Palette,
) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .w_full()
        .px(px(12.0))
        .py(px(9.0))
        .rounded(px(RADIUS_CONTROL))
        .bg(if selected {
            alpha(p.accent, 0.12)
        } else {
            p.bg_elevated
        })
        .border_1()
        .border_color(if selected { p.accent } else { p.border_subtle })
        .flex()
        .items_center()
        .gap(px(10.0))
        .cursor_pointer()
        .hover(|s| {
            s.bg(if selected {
                alpha(p.accent, 0.16)
            } else {
                p.bg_hover
            })
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(icon(
            leading,
            15.0,
            if selected { p.accent } else { p.text_secondary },
        ))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .child(
                    div()
                        .truncate()
                        .text_size(px(TEXT_CONTROL))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_primary)
                        .child(name.into()),
                )
                .when_some(meta, |d, m| {
                    d.child(div().text_size(px(10.5)).text_color(p.text_muted).child(m))
                }),
        )
        .when(selected, |d| d.child(icon(CHECK, 15.0, p.accent)))
}

fn choice_card(
    id: impl Into<ElementId>,
    title: &'static str,
    desc: &'static str,
    selected: bool,
    p: &Palette,
) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .flex_1()
        .min_w(px(0.0))
        .p(px(14.0))
        .rounded(px(RADIUS_CARD))
        .bg(if selected {
            alpha(p.accent, 0.12)
        } else {
            p.bg_elevated
        })
        .border_1()
        .border_color(if selected { p.accent } else { p.border_subtle })
        .flex()
        .flex_col()
        .gap(px(5.0))
        .cursor_pointer()
        .hover(|s| {
            s.bg(if selected {
                alpha(p.accent, 0.16)
            } else {
                p.bg_hover
            })
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(TEXT_CONTROL))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_primary)
                        .child(title),
                )
                .when(selected, |d| d.child(icon(CHECK, 14.0, p.accent))),
        )
        .child(
            div()
                .text_size(px(TEXT_CAPTION))
                .text_color(p.text_secondary)
                .child(desc),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn onboarding_defaults_prioritize_physical_devices_and_xlr_ch1() {
        let devices = vec![
            AudioDeviceInfo {
                id: "virt-1".into(),
                name: "Wave Link System (Elgato Virtual Audio)".into(),
                direction: AudioDirection::Output,
                is_default: true,
                is_elgato_virtual: true,
                sample_rate: 48_000,
                channels: 2,
            },
            AudioDeviceInfo {
                id: "virt-vb".into(),
                name: "CABLE Input (VB-Audio Virtual Cable)".into(),
                direction: AudioDirection::Output,
                is_default: false,
                is_elgato_virtual: false,
                sample_rate: 48_000,
                channels: 2,
            },
            AudioDeviceInfo {
                id: "virt-vm".into(),
                name: "VoiceMeeter Input (VB-Audio VoiceMeeter VAIO)".into(),
                direction: AudioDirection::Output,
                is_default: false,
                is_elgato_virtual: false,
                sample_rate: 48_000,
                channels: 2,
            },
            AudioDeviceInfo {
                id: "virt-sonar".into(),
                name: "SteelSeries Sonar - Gaming (SteelSeries Sonar Virtual Audio Device)".into(),
                direction: AudioDirection::Output,
                is_default: false,
                is_elgato_virtual: false,
                sample_rate: 48_000,
                channels: 2,
            },
            AudioDeviceInfo {
                id: "out-1".into(),
                name: "Speakers (Realtek)".into(),
                direction: AudioDirection::Output,
                is_default: false,
                is_elgato_virtual: false,
                sample_rate: 48_000,
                channels: 2,
            },
            AudioDeviceInfo {
                id: "out-2".into(),
                name: "Headphones (Focusrite USB Audio)".into(),
                direction: AudioDirection::Output,
                is_default: true,
                is_elgato_virtual: false,
                sample_rate: 48_000,
                channels: 2,
            },
            AudioDeviceInfo {
                id: "in-1".into(),
                name: "Analogue 1 + 2 (Focusrite USB Audio)".into(),
                direction: AudioDirection::Input,
                is_default: true,
                is_elgato_virtual: false,
                sample_rate: 48_000,
                channels: 2,
            },
        ];
        let state = MixerState::default_studio();
        let settings = UserSettings::default();
        let wiz = OnboardingState::new(&devices, &state, UiMode::Simple, &settings);
        assert_eq!(wiz.step, 0);
        // Prefers physical default output over virtual endpoint.
        assert_eq!(wiz.output_device_id.as_deref(), Some("out-2"));
        assert_eq!(wiz.secondary_output_device_id.as_deref(), Some("out-1"));
        assert_eq!(wiz.mic_device_id.as_deref(), Some("in-1"));
        assert_eq!(wiz.mic_input_mode, InputChannelMode::MonoLeft);
        assert!(!wiz.audiophile_mode);
        assert_eq!(wiz.ui_mode, UiMode::Simple);
        assert!(!wiz.load_voicemeeter_potato);
        assert!(!wiz.auto_separate_apps);

        let (phys, virt) = partition_physical_and_virtual(
            &devices
                .iter()
                .filter(|d| d.direction == AudioDirection::Output)
                .cloned()
                .collect::<Vec<_>>(),
        );
        assert_eq!(phys.len(), 2);
        assert_eq!(virt.len(), 4);
        assert_eq!(
            virt.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(),
            vec!["virt-1", "virt-vb", "virt-vm", "virt-sonar"]
        );
    }

    fn output(id: &str, name: &str, elgato: bool) -> AudioDeviceInfo {
        AudioDeviceInfo {
            id: id.into(),
            name: name.into(),
            direction: AudioDirection::Output,
            is_default: false,
            is_elgato_virtual: elgato,
            sample_rate: 48_000,
            channels: 2,
        }
    }

    #[test]
    fn transition_paths_apply_wave_link_and_voicemeeter_presets() {
        let mut settings = UserSettings::default();
        settings.set_mixer_layout(MixerLayout::Vertical);
        let state = MixerState::default_studio();
        let mut wiz = OnboardingState::new(&[], &state, UiMode::Pro, &settings);
        assert_eq!(wiz.path, TransitionPath::Fresh);
        assert_eq!(wiz.mixer_layout, MixerLayout::Vertical);

        wiz.setup_micfx = false;
        wiz.select_path(TransitionPath::WaveLink);
        assert_eq!(wiz.mixer_layout, MixerLayout::Matrix);
        assert_eq!(wiz.ui_mode, UiMode::Simple);
        assert!(!wiz.load_voicemeeter_potato);
        assert!(!wiz.auto_separate_apps);
        assert!(wiz.setup_micfx);
        assert_eq!(wiz.path.theme(), Some(ThemeId::WaveCharcoal));

        wiz.select_path(TransitionPath::Voicemeeter);
        assert_eq!(wiz.mixer_layout, MixerLayout::Vertical);
        assert_eq!(wiz.ui_mode, UiMode::Pro);
        assert!(wiz.load_voicemeeter_potato);
        assert_eq!(wiz.path.theme(), None);

        // Fresh keeps the user's Simple / Pro and layout choices intact and clears Potato preset.
        wiz.select_path(TransitionPath::Fresh);
        assert_eq!(wiz.ui_mode, UiMode::Pro);
        assert_eq!(wiz.mixer_layout, MixerLayout::Vertical);
        assert!(!wiz.load_voicemeeter_potato);
        assert_eq!(wiz.path.theme(), None);

        let launch_sep = UserSettings {
            auto_separate_apps_on_launch: true,
            ..UserSettings::default()
        };
        let wiz_launch = OnboardingState::new(&[], &state, UiMode::Simple, &launch_sep);
        assert!(wiz_launch.auto_separate_apps);
    }

    #[test]
    fn xlr_input_mode_follows_the_mic_channel_and_offers_ch2() {
        let settings = UserSettings::default();
        let mut state = MixerState::default_studio();
        let wiz = OnboardingState::new(&[], &state, UiMode::Simple, &settings);
        assert_eq!(wiz.mic_input_mode, InputChannelMode::Stereo);

        let mic = state
            .channels
            .iter_mut()
            .find(|c| c.kind == ChannelKind::Mic)
            .unwrap();
        mic.input_mode = InputChannelMode::MonoRight;
        let wiz = OnboardingState::new(&[], &state, UiMode::Simple, &settings);
        assert_eq!(wiz.mic_input_mode, InputChannelMode::MonoRight);

        let modes: Vec<_> = MIC_INPUT_MODES.iter().map(|(_, m)| *m).collect();
        assert_eq!(
            modes,
            vec![
                InputChannelMode::Stereo,
                InputChannelMode::MonoLeft,
                InputChannelMode::MonoRight
            ]
        );
    }

    #[test]
    fn onboarding_defaults_use_stereo_for_laptop_and_headset_mics() {
        let devices = vec![
            AudioDeviceInfo {
                id: "realtek-mic".into(),
                name: "Microphone Array (AMD Audio Device)".into(),
                direction: AudioDirection::Input,
                is_default: true,
                is_elgato_virtual: false,
                sample_rate: 48_000,
                channels: 2,
            },
            AudioDeviceInfo {
                id: "out-realtek".into(),
                name: "Headphones (Realtek(R) Audio)".into(),
                direction: AudioDirection::Output,
                is_default: true,
                is_elgato_virtual: false,
                sample_rate: 48_000,
                channels: 2,
            },
        ];
        let settings = UserSettings::default();
        let state = MixerState::default_studio();
        let wiz = OnboardingState::new(&devices, &state, UiMode::Simple, &settings);
        assert_eq!(wiz.mic_device_id.as_deref(), Some("realtek-mic"));
        assert_eq!(wiz.mic_input_mode, InputChannelMode::Stereo);
        assert_eq!(wiz.output_device_id.as_deref(), Some("out-realtek"));
    }

    #[test]
    fn micfx_routes_only_the_mic_into_a_virtual_mix_on_the_two_way_cable() {
        use crate::audio::MockAudioBackend;
        use crate::storage::InMemoryProfileRepository;
        use std::sync::Arc;

        // Elgato endpoints are one-way: no MicFX target without a real loopback cable.
        let elgato_only = [output(
            "wl",
            "Wave Link Stream (Elgato Virtual Audio)",
            true,
        )];
        assert!(detect_virtual_sink_summary(&elgato_only)
            .recommended_discord_output
            .is_none());
        let devices = [
            output("wl", "Wave Link Stream (Elgato Virtual Audio)", true),
            output("virt-vb", "CABLE Input (VB-Audio Virtual Cable)", false),
        ];
        let (sink, _) = detect_virtual_sink_summary(&devices)
            .recommended_discord_output
            .unwrap();
        assert_eq!(sink.id, "virt-vb");

        let svc = MixerService::new(
            MixerState::default_studio(),
            Arc::new(MockAudioBackend::new()),
            Arc::new(InMemoryProfileRepository::with_default_profiles()),
        )
        .unwrap();
        let channels = svc.state_snapshot().channels;
        let mic_id = channels
            .iter()
            .find(|c| c.kind == ChannelKind::Mic)
            .unwrap()
            .id;
        let other_id = channels.iter().find(|c| c.id != mic_id).unwrap().id;

        // A stale hardware "micfx" mix with game audio routed in gets reused and cleaned up.
        let stale = svc.create_mix("micfx", MixKind::Hardware, None).unwrap();
        svc.set_channel_mix_send(other_id, stale.id, None, None, Some(true))
            .unwrap();

        for _ in 0..2 {
            let mix_id = setup_micfx_mix(&svc, mic_id, &sink.id).unwrap();
            assert_eq!(mix_id, stale.id);
            let state = svc.state_snapshot();
            assert_eq!(state.custom_mixes.len(), 1);
            let mix = &state.custom_mixes[0];
            assert_eq!(mix.kind, MixKind::Virtual);
            assert_eq!(mix.output_device_id.as_deref(), Some("virt-vb"));
            for ch in &state.channels {
                let routed = ch
                    .custom_sends
                    .iter()
                    .any(|s| s.mix_id == mix_id && s.routed && !s.muted);
                assert_eq!(routed, ch.id == mic_id, "{}", ch.name);
            }
        }
    }

    #[test]
    fn onboarding_seeds_wavelink_workspace_without_overwriting_existing() {
        let dir = tempfile::tempdir().unwrap();
        let state_path = dir.path().join("state.json");

        // When current state is already Potato, seeding Wave Link falls back to default_studio.
        let vm_state = MixerState::voicemeeter_potato_preset(&[]);
        seed_wavelink_workspace_if_missing(&state_path, &vm_state);
        let seeded = load_workspace_snapshot(&state_path, MixerWorkspace::WaveLink)
            .unwrap()
            .expect("Wave Link workspace seeded");
        assert!(!seeded.master.voicemeeter_mode);
        assert!(seeded.custom_mixes.is_empty());

        // Existing Wave Link workspace snapshot is never overwritten on re-seed.
        let mut custom_wl = MixerState::default_studio();
        custom_wl.channels[0].monitor_gain_db = -9.5;
        save_workspace_snapshot(
            &state_path,
            MixerWorkspace::WaveLink,
            &custom_wl.to_snapshot(),
        )
        .unwrap();
        seed_wavelink_workspace_if_missing(&state_path, &MixerState::default_studio());
        let preserved = load_workspace_snapshot(&state_path, MixerWorkspace::WaveLink)
            .unwrap()
            .unwrap();
        assert_eq!(preserved.channels[0].monitor_gain_db, -9.5);
    }

    #[test]
    fn onboarding_voicemeeter_path_never_enables_wavelink_micfx_or_dual_output() {
        let mut wiz = OnboardingState::new(
            &[],
            &MixerState::default_studio(),
            UiMode::Simple,
            &UserSettings::default(),
        );
        wiz.select_path(TransitionPath::WaveLink);
        assert!(wiz.setup_micfx);
        assert!(!wiz.load_voicemeeter_potato);
        assert_eq!(wiz.mixer_layout, MixerLayout::Matrix);

        wiz.dual_output = true;
        wiz.select_path(TransitionPath::Voicemeeter);
        assert!(wiz.load_voicemeeter_potato);
        assert_eq!(wiz.mixer_layout, MixerLayout::Vertical);
        assert!(
            !wiz.setup_micfx,
            "Voicemeeter must not inject a 9th MicFX mix"
        );
        assert!(!wiz.dual_output, "Voicemeeter uses independent A1-A5 buses");
        assert!(!wiz.auto_separate_apps);
    }
}
