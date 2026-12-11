//! Plug-and-play 3-step Setup Wizard with Dual-Output (Headset/IEM + Speakers),
//! Audiophile Mode, physical-first device sorting, Focusrite Ch 1 (XLR) toggle,
//! Workspace Mode (Simple/Pro + opt-in Voicemeeter), and frosted scroll-lock.

use std::rc::Rc;
use std::time::Duration;

use gpui::assets::IconName;
use gpui::{
    div, ease_out_quint, prelude::*, px, Animation, AnimationExt, Context, Div, ElementId,
    FontWeight, IntoElement, MouseButton,
};

use crate::audio::app_routing::{classify_virtual_sink, detect_virtual_sink_summary};
use crate::domain::models::{
    AudioDeviceInfo, AudioDirection, BananaBus, ChannelKind, InputChannelMode, MixerState,
    VoicePreset,
};
use crate::system::settings::UserSettings;
use crate::ui::components::controls::{button, primary_button, segmented, switch, ViewAction};
use crate::ui::design::icons::{
    brand_mark, icon, AUDIOPHILE_WAVE, CHECK, HEADPHONES, IEM_EARPHONE, MICROPHONE, SLIDERS,
    SPEAKERS_DUAL, WAVE,
};
use crate::ui::design::theme::{alpha, modal_shadows, opaque, specular_top_rim, Palette};
use crate::ui::design::tokens::{RADIUS_CARD, RADIUS_CONTROL, RADIUS_PILL};
use crate::ui::design::typography::{TEXT_CAPTION, TEXT_CONTROL, TEXT_PAGE_TITLE};
use crate::ui::model::{device_display_name, UiMode};
use crate::ui::overlays::popovers::ToastKind;
use crate::ui::state::{clamp_scroll_y, MixerView};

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnboardingState {
    pub step: usize,
    pub dual_output: bool,
    pub picking_secondary: bool,
    pub output_device_id: Option<String>,
    pub secondary_output_device_id: Option<String>,
    pub audiophile_mode: bool,
    pub mic_device_id: Option<String>,
    pub mic_xlr_ch1_only: bool,
    pub ui_mode: UiMode,
    pub voicemeeter_mode: bool,
    pub voice_preset: VoicePreset,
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
        let mic_xlr_ch1_only = mic_ch.is_none_or(|c| c.input_mode == InputChannelMode::MonoLeft);

        Self {
            step: 0,
            dual_output,
            picking_secondary: false,
            output_device_id,
            secondary_output_device_id,
            audiophile_mode: settings.audiophile_mode,
            mic_device_id,
            mic_xlr_ch1_only,
            ui_mode,
            voicemeeter_mode: settings.voicemeeter_mode,
            voice_preset: VoicePreset::Natural,
        }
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
        cx.notify();
    }

    pub(crate) fn skip_onboarding(&mut self, cx: &mut Context<Self>) {
        self.settings.onboarding_completed = true;
        self.save_user_settings();
        self.onboarding = None;
        cx.notify();
    }

    pub(crate) fn finish_onboarding(&mut self, cx: &mut Context<Self>) {
        let Some(wiz) = self.onboarding.take() else {
            return;
        };
        self.settings.onboarding_completed = true;
        self.set_bus_device(BananaBus::A1, wiz.output_device_id.clone(), cx);

        if wiz.dual_output {
            let sec = wiz
                .secondary_output_device_id
                .filter(|id| Some(id) != wiz.output_device_id.as_ref());
            self.set_secondary_speakers_device(sec, cx);
        } else {
            self.set_secondary_speakers_device(None, cx);
        }

        let mic_id = self
            .state
            .channels
            .iter()
            .find(|c| c.kind == ChannelKind::Mic)
            .or_else(|| self.state.channels.first())
            .map(|c| c.id);
        if let Some(id) = mic_id {
            self.set_channel_input(id, wiz.mic_device_id, cx);
            let mode = if wiz.mic_xlr_ch1_only {
                InputChannelMode::MonoLeft
            } else {
                InputChannelMode::Stereo
            };
            self.set_channel_input_mode(id, mode, cx);
        }

        self.set_ui_mode(wiz.ui_mode, cx);
        self.set_voicemeeter_mode(wiz.voicemeeter_mode, cx);
        if wiz.audiophile_mode != self.settings.audiophile_mode {
            self.set_audiophile_mode(wiz.audiophile_mode, cx);
        } else {
            self.save_user_settings();
        }
        self.push_toast("You're all set — happy mixing.", ToastKind::Success, cx);
    }

    pub(crate) fn render_onboarding(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let wiz = self.onboarding.as_ref()?;
        let p = self.palette();
        let dark = self.is_dark();

        let (step_icon, title, subtitle) = match wiz.step {
            0 => (
                WAVE,
                "Welcome to AudLink",
                "Pick your headphones / IEMs, optional desktop speakers, and playback fidelity.",
            ),
            1 => (
                MICROPHONE,
                "Microphone & XLR Interface",
                "Select your mic and silence unused Ch 2 Hi-Z static on 2-channel interfaces.",
            ),
            _ => (
                SLIDERS,
                "Workspace Mode",
                "Choose a clean everyday mixer or unlock Pro studio metering and routing.",
            ),
        };

        let dots = (0..3).fold(div().flex().items_center().gap(px(6.0)), |row, idx| {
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
            0 => self.wizard_step_listening(wiz, &p, cx).into_any_element(),
            1 => self.wizard_step_microphone(wiz, &p, cx).into_any_element(),
            _ => self.wizard_step_workspace(wiz, &p, cx).into_any_element(),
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
                                if let Some(w) = &mut v.onboarding {
                                    w.step = w.step.saturating_sub(1);
                                    v.reset_wizard_scroll();
                                    cx.notify();
                                }
                            }),
                        ))
                    })
                    .child(if step < 2 {
                        primary_button("wiz-next", "Continue", &p).on_click(cx.listener(
                            |v, _, _, cx| {
                                if let Some(w) = &mut v.onboarding {
                                    w.step = (w.step + 1).min(2);
                                    v.reset_wizard_scroll();
                                    cx.notify();
                                }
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
                                .w(px(600.0))
                                .max_h(px(640.0))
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
                                    div()
                                        .w_full()
                                        .p(px(22.0))
                                        .flex()
                                        .flex_col()
                                        .gap(px(16.0))
                                        .child(header)
                                        .child(body)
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

    /// Step 1: Single Output vs Headset/IEM + Speakers, physical-first list, Audiophile Mode card.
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

        let mode_row = div()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(
                div()
                    .text_size(px(TEXT_CONTROL))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.text_secondary)
                    .child("Output Setup"),
            )
            .child(segmented(
                "wiz-out-mode",
                vec![
                    ("Single Output".into(), !wiz.dual_output, single_act),
                    ("Headset / IEM + Speakers".into(), wiz.dual_output, dual_act),
                ],
                p,
                cx,
            ));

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
            .max_h(px(250.0))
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
            .child(list)
            .child(audiophile_card)
    }

    /// Step 2: Physical Microphone selection + Focusrite Ch 1 (XLR Only) static-removal toggle.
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
            .max_h(px(240.0))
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
                        cx.notify();
                    }
                })),
            );

        if !physical.is_empty() {
            mic_list = mic_list.child(section_label("Physical Microphones & Audio Interfaces", p));
            for (idx, dev) in physical.iter().enumerate() {
                let dev_id = dev.id.clone();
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
                            cx.notify();
                        }
                    })),
                );
            }
        }

        let xlr_card = div()
            .flex_none()
            .p(px(12.0))
            .rounded(px(RADIUS_CARD))
            .bg(if wiz.mic_xlr_ch1_only {
                alpha(p.accent, 0.10)
            } else {
                p.bg_elevated
            })
            .border_1()
            .border_color(if wiz.mic_xlr_ch1_only {
                alpha(p.accent, 0.45)
            } else {
                p.border_subtle
            })
            .flex()
            .items_center()
            .gap(px(10.0))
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
                            .child("Ch 1 (XLR Only) — Remove Ch 2 Hi-Z Static"),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_CAPTION))
                            .text_color(p.text_secondary)
                            .child("Recommended for Focusrite Scarlett & 2-ch USB interfaces: centers your XLR mic and mutes unplugged Ch 2 instrument noise."),
                    ),
            )
            .child(switch(
                "wiz-xlr-ch1-sw",
                wiz.mic_xlr_ch1_only,
                p.accent,
                p,
                cx,
                |v, cx| {
                    if let Some(w) = &mut v.onboarding {
                        w.mic_xlr_ch1_only = !w.mic_xlr_ch1_only;
                        cx.notify();
                    }
                },
            ));

        let sink_summary = detect_virtual_sink_summary(&self.devices);
        let has_virtual_sink = sink_summary.recommended_discord_output.is_some();
        let (sink_color, sink_text) = match &sink_summary.recommended_discord_output {
            Some((_, provider)) => {
                let hint = sink_summary
                    .discord_capture_hint()
                    .unwrap_or_else(|| provider.label().to_owned());
                (
                    p.success,
                    format!(
                        "Discord MicFX ready ({}) — route Stream Mix in Routing & pick \"{hint}\" in Discord.",
                        provider.label()
                    ),
                )
            }
            None => (
                p.text_muted,
                "Zero-Driver mode active · Optional: get free WHQL VB-Cable in Routing for Discord MicFX."
                    .to_owned(),
            ),
        };
        let sink_badge = div()
            .flex_none()
            .px(px(10.0))
            .py(px(7.0))
            .rounded(px(RADIUS_CONTROL))
            .bg(p.bg_inset)
            .border_1()
            .border_color(if has_virtual_sink {
                alpha(p.success, 0.35)
            } else {
                p.bg_subtle
            })
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .size(px(6.0))
                    .flex_none()
                    .rounded(px(RADIUS_PILL))
                    .bg(sink_color),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(TEXT_CAPTION))
                    .text_color(p.text_secondary)
                    .child(sink_text),
            );

        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(mic_list)
            .child(xlr_card)
            .child(sink_badge)
    }

    /// Step 3: Workspace Mode (Simple Recommended vs Pro) + explicit opt-in Voicemeeter A1–B2 box.
    fn wizard_step_workspace(
        &self,
        wiz: &OnboardingState,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let mode_cards = div()
            .flex()
            .gap(px(10.0))
            .child(
                choice_card(
                    "wiz-mode-simple",
                    "Simple (Recommended)",
                    "Clean plain-English faders for My Mix & Stream Mix with % levels and 1-click voice presets.",
                    wiz.ui_mode == UiMode::Simple,
                    p,
                )
                .on_click(cx.listener(|v, _, _, cx| {
                    if let Some(w) = &mut v.onboarding {
                        w.ui_mode = UiMode::Simple;
                        cx.notify();
                    }
                })),
            )
            .child(
                choice_card(
                    "wiz-mode-pro",
                    "Pro",
                    "Unlocks dB readouts, Solo, Mono, Focusrite XLR input routing, 8-band Visual EQ, and VST plugins.",
                    wiz.ui_mode == UiMode::Pro,
                    p,
                )
                .on_click(cx.listener(|v, _, _, cx| {
                    if let Some(w) = &mut v.onboarding {
                        w.ui_mode = UiMode::Pro;
                        cx.notify();
                    }
                })),
            );

        let vm_opt_in = div()
            .id("wiz-vm-optin")
            .p(px(12.0))
            .rounded(px(RADIUS_CARD))
            .bg(if wiz.voicemeeter_mode {
                alpha(p.warn, 0.12)
            } else {
                p.bg_elevated
            })
            .border_1()
            .border_color(if wiz.voicemeeter_mode {
                alpha(p.warn, 0.45)
            } else {
                p.border_subtle
            })
            .flex()
            .items_center()
            .gap(px(12.0))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|v, _, _, cx| {
                if let Some(w) = &mut v.onboarding {
                    w.voicemeeter_mode = !w.voicemeeter_mode;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .size(px(18.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(5.0))
                    .bg(if wiz.voicemeeter_mode {
                        p.warn
                    } else {
                        p.bg_inset
                    })
                    .border_1()
                    .border_color(if wiz.voicemeeter_mode {
                        p.warn
                    } else {
                        p.border_subtle
                    })
                    .when(wiz.voicemeeter_mode, |d| d.child(icon(CHECK, 12.0, p.white))),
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
                            .child("Voicemeeter A1–B2 Bus Routing (Opt-In)"),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_CAPTION))
                            .text_color(p.text_secondary)
                            .child("Optional power-user matrix: shows A1–A3 / B1–B2 bus switches on channels and independent A2/A3/B2 outputs."),
                    ),
            );

        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(mode_cards)
            .child(vm_opt_in)
    }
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
        assert!(wiz.mic_xlr_ch1_only);
        assert!(!wiz.voicemeeter_mode);
        assert!(!wiz.audiophile_mode);
        assert_eq!(wiz.ui_mode, UiMode::Simple);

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
}
