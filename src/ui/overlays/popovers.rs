//! Opaque anchored popovers (Menu, Add Channel [Running App | Audio Device | Blank], Hidden,
//! Channel Menu, Tabbed Source Picker [Running Apps | Audio Devices], Output Device Pickers)
//! and bottom-right Sonner-style toasts.

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    div, ease_out_quint, prelude::*, px, Animation, AnimationExt, Context, Div, ElementId,
    FontWeight, IntoElement, MouseButton, Pixels, Point, SharedString, Size, Window,
};

use crate::audio::app_discovery::process_stem;
use crate::domain::models::{
    AudioAppInfo, AudioDirection, AudioSource, BananaBus, ChannelId, MixId,
};
use crate::ui::components::app_avatar::{app_icon_badge, channel_avatar};
use crate::ui::components::controls::{
    caption, divider, gated_skeleton_rows, icon_button, menu_item, segmented, text_input,
    TextFieldId, ViewAction,
};
use crate::ui::design::icons::{
    icon, CHECK, EYE, EYE_OFF, MICROPHONE, PENCIL, PLUS, REFRESH, SEARCH, SLIDERS, SPARKLES,
    SPEAKER, STOP_SQUARE, TRASH, VOLUME, WAVE,
};
use crate::ui::design::theme::{modal_shadows, opaque, specular_top_rim, Palette};
use crate::ui::design::tokens::{RADIUS_CARD, RADIUS_CONTROL, RADIUS_PILL};
use crate::ui::design::typography::{TEXT_CAPTION, TEXT_CONTROL};
use crate::ui::model::{channel_kind_label, ADDABLE_KINDS};
use crate::ui::pages::channel_card::kind_visual;
use crate::ui::state::{clamp_scroll_y, MixerView};

/// Active tab inside the `ChannelSource` picker popover.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SourcePickerTab {
    #[default]
    RunningApps,
    AudioDevices,
}

/// Active tab inside the `+ Add Channel` popover.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AddChannelTab {
    #[default]
    RunningApp,
    AudioDevice,
    Blank,
}

/// Anchored popover menus shown on the priority-1 deferred layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PopoverKind {
    Menu,
    Add,
    Hidden,
    ChannelMenu(ChannelId),
    ChannelSource(ChannelId),
    OutputDevice(BananaBus),
    SecondarySpeakers,
    VoicemeeterOutputs,
    CustomMixOutputDevice(MixId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Success,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    pub(crate) id: u64,
    pub(crate) text: SharedString,
    pub(crate) kind: ToastKind,
}

/// Filters running audio apps by display name or executable name.
pub(crate) fn filter_audio_apps<'a>(
    apps: &'a [AudioAppInfo],
    query: &str,
) -> Vec<&'a AudioAppInfo> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return apps.iter().collect();
    }
    apps.iter()
        .filter(|a| {
            a.display_name.to_ascii_lowercase().contains(&q)
                || a.process_name.to_ascii_lowercase().contains(&q)
        })
        .collect()
}

/// Clamps a popover's top-left corner inside the viewport with an 8px safety margin.
pub(crate) fn clamp_popover_origin(
    at: Point<Pixels>,
    viewport: Size<Pixels>,
    width: f32,
    est_height: f32,
) -> (f32, f32) {
    const MARGIN: f32 = 8.0;
    let vp_w = f32::from(viewport.width);
    let vp_h = f32::from(viewport.height);
    let x = f32::from(at.x)
        .min((vp_w - width - MARGIN).max(MARGIN))
        .max(MARGIN);
    let y = f32::from(at.y)
        .min((vp_h - est_height - MARGIN).max(MARGIN))
        .max(MARGIN);
    (x, y)
}

impl MixerView {
    pub(crate) fn render_popover_layer(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let (kind, at) = self.popover.as_ref()?;
        let p = self.palette();
        let dark = self.is_dark();
        let (width, est_h, body) = match kind.clone() {
            PopoverKind::Menu => self.popover_menu(&p, cx),
            PopoverKind::Add => self.popover_add(&p, cx),
            PopoverKind::Hidden => self.popover_hidden(&p, cx),
            PopoverKind::ChannelMenu(id) => self.popover_channel_menu(id, &p, cx)?,
            PopoverKind::ChannelSource(id) => self.popover_channel_source(id, &p, cx)?,
            PopoverKind::OutputDevice(bus) => self.popover_output_device(bus, &p, cx),
            PopoverKind::SecondarySpeakers => self.popover_secondary_speakers(&p, cx),
            PopoverKind::VoicemeeterOutputs => self.popover_voicemeeter_outputs(&p, cx),
            PopoverKind::CustomMixOutputDevice(mix_id) => {
                self.popover_custom_mix_device(mix_id, &p, cx)?
            }
        };
        let (x, y) = clamp_popover_origin(*at, window.viewport_size(), width, est_h);

        // Two-sibling overlay: Sibling 1 (`backdrop`) occludes & eats background clicks/scrolls;
        // Sibling 2 (`card`) sits above with NO `.occlude()` and a bounded `ScrollHandle` list.
        Some(
            div()
                .id("popover-layer")
                .absolute()
                .inset_0()
                .child(
                    div()
                        .id("popover-backdrop")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .on_scroll(|_, _, cx| cx.stop_propagation())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|view, _, _, cx| view.close_popover(cx)),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|view, _, _, cx| view.close_popover(cx)),
                        ),
                )
                .child(
                    div()
                        .id("popover-card")
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(width))
                        .max_h(px(420.0))
                        .overflow_hidden()
                        .rounded(px(RADIUS_CARD))
                        .bg(opaque(p.bg_surface))
                        .border_1()
                        .border_color(p.border_subtle)
                        .shadow(modal_shadows(dark))
                        .flex()
                        .flex_col()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .flex_none()
                                .h(px(1.0))
                                .w_full()
                                .bg(specular_top_rim(dark)),
                        )
                        .child(
                            div()
                                .id("popover-scroll")
                                .w_full()
                                .max_h(px(380.0))
                                .overflow_y_scroll()
                                .track_scroll(&self.popover_scroll)
                                .on_scroll(cx.listener(|view, _, _, cx| {
                                    clamp_scroll_y(&view.popover_scroll);
                                    cx.stop_propagation();
                                }))
                                .p(px(8.0))
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .child(body),
                        )
                        .with_animation(
                            ElementId::Name(format!("pop-anim-{}", self.popover_nonce).into()),
                            Animation::new(Duration::from_millis(170))
                                .with_easing(ease_out_quint()),
                            |el, delta| el.opacity(0.2 + 0.8 * delta),
                        ),
                ),
        )
    }

    fn popover_menu(&self, p: &Palette, cx: &mut Context<Self>) -> (f32, f32, Div) {
        let mut col = div().flex().flex_col().gap(px(2.0));
        col = col.child(caption("Profiles", p));

        if self.profiles.is_empty() {
            col = col.child(
                div()
                    .px(px(8.0))
                    .py(px(6.0))
                    .text_size(px(TEXT_CONTROL))
                    .text_color(p.text_muted)
                    .child("No saved profiles yet"),
            );
        } else {
            for (idx, prof) in self.profiles.iter().enumerate() {
                let name = prof.name.clone();
                let active = self.state.active_profile.as_deref() == Some(name.as_str());
                let click_name = name.clone();
                col = col.child(
                    menu_item(
                        ElementId::Name(format!("pop-prof-{idx}").into()),
                        None,
                        name,
                        active,
                        p.text_primary,
                        p,
                    )
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.close_popover(cx);
                        view.activate_profile(&click_name, cx);
                    })),
                );
            }
        }

        let has_active = self.state.active_profile.is_some();
        col = col.child(
            menu_item(
                "pop-save-mix",
                Some(PLUS),
                "Save Current Mix",
                false,
                p.text_primary,
                p,
            )
            .on_click(cx.listener(move |view, _, _, cx| {
                view.close_popover(cx);
                view.save_mix(!has_active, cx);
            })),
        );
        if has_active {
            col = col.child(
                menu_item(
                    "pop-save-new",
                    Some(PLUS),
                    "Save as New Profile",
                    false,
                    p.text_primary,
                    p,
                )
                .on_click(cx.listener(|view, _, _, cx| {
                    view.close_popover(cx);
                    view.save_mix(true, cx);
                })),
            );
        }

        let running = self.engine_status.running;
        col = col
            .child(divider(p))
            .child(caption("Studio", p))
            .child(
                menu_item(
                    "pop-engine",
                    Some(if running { STOP_SQUARE } else { WAVE }),
                    if running {
                        "Stop Audio Engine"
                    } else {
                        "Start Audio Engine"
                    },
                    false,
                    if running { p.text_primary } else { p.success },
                    p,
                )
                .on_click(cx.listener(|view, _, _, cx| {
                    view.close_popover(cx);
                    view.toggle_audio_engine(cx);
                })),
            )
            .child(
                menu_item(
                    "pop-wizard",
                    Some(SPARKLES),
                    "Run Setup Wizard",
                    false,
                    p.text_primary,
                    p,
                )
                .on_click(cx.listener(|view, _, _, cx| {
                    view.close_popover(cx);
                    view.open_onboarding(cx);
                })),
            )
            .child(divider(p))
            .child(
                menu_item(
                    "pop-reset",
                    Some(SLIDERS),
                    "Reset to Studio Defaults",
                    false,
                    p.danger,
                    p,
                )
                .on_click(cx.listener(|view, _, _, cx| {
                    view.close_popover(cx);
                    view.reset_studio(cx);
                })),
            )
            .child(
                div()
                    .px(px(8.0))
                    .pt(px(6.0))
                    .pb(px(2.0))
                    .text_size(px(TEXT_CAPTION))
                    .text_color(p.text_muted)
                    .child(format!(
                        "{} · {} kHz · API {}",
                        self.engine_status.backend_name,
                        self.engine_status.sample_rate / 1_000,
                        self.config.bind_addr
                    )),
            );

        let est_h = (self.profiles.len().max(1) as f32) * 32.0 + 220.0;
        (252.0, est_h.min(390.0), col)
    }

    fn popover_add(&self, p: &Palette, cx: &mut Context<Self>) -> (f32, f32, Div) {
        let tab = self.add_channel_tab;
        let to_app: ViewAction = Rc::new(|v, cx| {
            v.add_channel_tab = AddChannelTab::RunningApp;
            v.reset_popover_scroll();
            v.refresh_audio_apps(cx);
            cx.notify();
        });
        let to_dev: ViewAction = Rc::new(|v, cx| {
            v.add_channel_tab = AddChannelTab::AudioDevice;
            v.reset_popover_scroll();
            cx.notify();
        });
        let to_blank: ViewAction = Rc::new(|v, cx| {
            v.add_channel_tab = AddChannelTab::Blank;
            v.reset_popover_scroll();
            cx.notify();
        });

        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(caption("Add Channel", p))
                    .when(tab == AddChannelTab::RunningApp, |d| {
                        d.child(
                            icon_button("pop-add-app-ref", REFRESH, p.text_secondary, p)
                                .size(px(24.0))
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.refresh_audio_apps(cx);
                                })),
                        )
                    }),
            )
            .child(segmented(
                "pop-add-tabs",
                vec![
                    (
                        "Running App".into(),
                        tab == AddChannelTab::RunningApp,
                        to_app,
                    ),
                    (
                        "Audio Device".into(),
                        tab == AddChannelTab::AudioDevice,
                        to_dev,
                    ),
                    ("Blank".into(), tab == AddChannelTab::Blank, to_blank),
                ],
                p,
                cx,
            ));

        match tab {
            AddChannelTab::RunningApp => {
                col = col.child(text_input(
                    "pop-add-search",
                    TextFieldId::SourceSearch,
                    &self.source_search,
                    "Filter running apps...",
                    Some(SEARCH),
                    self.focused_field == Some(TextFieldId::SourceSearch),
                    p,
                    cx,
                ));
                if self.loading_apps && self.audio_apps.is_empty() {
                    col = col.child(gated_skeleton_rows("add-apps", 4, self.apps_nonce, p));
                } else {
                    let apps = filter_audio_apps(&self.audio_apps, &self.source_search);
                    if apps.is_empty() {
                        col = col.child(
                            div()
                                .py(px(16.0))
                                .text_center()
                                .text_size(px(TEXT_CONTROL))
                                .text_color(p.text_muted)
                                .child("No matching running apps found."),
                        );
                    } else {
                        for (idx, app) in apps.into_iter().take(24).enumerate() {
                            let app_clone = app.clone();
                            let subtitle = self.window_titles.get(&app.pid).cloned();
                            col = col.child(
                                app_picker_row(
                                    ElementId::Name(format!("pop-add-app-{idx}").into()),
                                    app,
                                    subtitle,
                                    false,
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |view, _, _, cx| {
                                        view.close_popover(cx);
                                        view.add_channel_from_app(app_clone.clone(), cx);
                                    },
                                )),
                            );
                        }
                    }
                }
                (312.0, 390.0, col)
            }
            AddChannelTab::AudioDevice => {
                let inputs = self.devices_in(AudioDirection::Input);
                let outputs = self.devices_in(AudioDirection::Output);
                col = col
                    .child(caption("Quick Presets", p))
                    .child(
                        menu_item(
                            "pop-add-def-mic",
                            Some(MICROPHONE),
                            "Default Microphone",
                            false,
                            p.text_primary,
                            p,
                        )
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.close_popover(cx);
                            view.add_channel_with_source(
                                "Mic",
                                crate::domain::models::ChannelKind::Mic,
                                AudioSource::DefaultInput,
                                cx,
                            );
                        })),
                    )
                    .child(
                        menu_item(
                            "pop-add-sys-loop",
                            Some(SPEAKER),
                            "System Audio (Loopback)",
                            false,
                            p.text_primary,
                            p,
                        )
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.close_popover(cx);
                            view.add_channel_with_source(
                                "System",
                                crate::domain::models::ChannelKind::System,
                                AudioSource::DefaultSystemLoopback,
                                cx,
                            );
                        })),
                    );
                if !inputs.is_empty() {
                    col = col.child(divider(p)).child(caption("Input Microphones", p));
                    for (idx, dev) in inputs.iter().enumerate() {
                        let dev_id = dev.id.clone();
                        let name = dev.name.clone();
                        col = col.child(
                            menu_item(
                                ElementId::Name(format!("pop-add-in-{idx}").into()),
                                Some(MICROPHONE),
                                name.clone(),
                                false,
                                p.text_primary,
                                p,
                            )
                            .on_click(cx.listener(
                                move |view, _, _, cx| {
                                    view.close_popover(cx);
                                    view.add_channel_with_source(
                                        &name,
                                        crate::domain::models::ChannelKind::Mic,
                                        AudioSource::InputDevice {
                                            device_id: dev_id.clone(),
                                        },
                                        cx,
                                    );
                                },
                            )),
                        );
                    }
                }
                if !outputs.is_empty() {
                    col = col
                        .child(divider(p))
                        .child(caption("Playback Devices (Loopback)", p));
                    for (idx, dev) in outputs.iter().enumerate() {
                        let dev_id = dev.id.clone();
                        let name = dev.name.clone();
                        col = col.child(
                            menu_item(
                                ElementId::Name(format!("pop-add-out-{idx}").into()),
                                Some(SPEAKER),
                                name.clone(),
                                false,
                                p.text_primary,
                                p,
                            )
                            .on_click(cx.listener(
                                move |view, _, _, cx| {
                                    view.close_popover(cx);
                                    view.add_channel_with_source(
                                        &name,
                                        crate::domain::models::ChannelKind::Aux,
                                        AudioSource::LoopbackDevice {
                                            device_id: dev_id.clone(),
                                        },
                                        cx,
                                    );
                                },
                            )),
                        );
                    }
                }
                (312.0, 390.0, col)
            }
            AddChannelTab::Blank => {
                for (idx, kind) in ADDABLE_KINDS.into_iter().enumerate() {
                    let (svg_data, tint) = kind_visual(kind, p);
                    col = col.child(
                        div()
                            .id(ElementId::Name(format!("pop-add-blank-{idx}").into()))
                            .w_full()
                            .h(px(30.0))
                            .px(px(8.0))
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .rounded(px(6.0))
                            .text_size(px(TEXT_CONTROL))
                            .text_color(p.text_primary)
                            .cursor_pointer()
                            .hover(|s| s.bg(p.bg_hover))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(icon(svg_data, 15.0, tint))
                            .child(channel_kind_label(kind))
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.close_popover(cx);
                                view.add_channel(kind, cx);
                            })),
                    );
                }
                (288.0, 340.0, col)
            }
        }
    }

    fn popover_hidden(&self, p: &Palette, cx: &mut Context<Self>) -> (f32, f32, Div) {
        let hidden: Vec<_> = self
            .state
            .channels
            .iter()
            .filter(|c| c.hidden)
            .cloned()
            .collect();
        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(caption("Hidden Channels", p));

        for ch in &hidden {
            let id = ch.id;
            col = col.child(
                div()
                    .id(ElementId::Name(format!("pop-show-{}", id.0).into()))
                    .w_full()
                    .h(px(34.0))
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(p.bg_hover))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(channel_avatar(ch, 20.0, p))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .text_size(px(TEXT_CONTROL))
                            .text_color(p.text_primary)
                            .child(ch.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_CONTROL))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.accent)
                            .child("Show"),
                    )
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.set_channel_hidden(id, false, cx);
                        if view.hidden_count() == 0 {
                            view.close_popover(cx);
                        }
                    })),
            );
        }

        if hidden.len() > 1 {
            col = col.child(divider(p)).child(
                menu_item(
                    "pop-show-all",
                    Some(EYE),
                    "Show All Hidden",
                    false,
                    p.accent,
                    p,
                )
                .on_click(cx.listener(|view, _, _, cx| {
                    view.close_popover(cx);
                    view.show_all_hidden(cx);
                })),
            );
        }

        let est_h = (hidden.len() as f32) * 36.0 + 76.0;
        (240.0, est_h.min(340.0), col)
    }

    fn popover_channel_menu(
        &self,
        id: ChannelId,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Option<(f32, f32, Div)> {
        let ch = self.channel(id)?;
        let cur_name = ch.name.clone();
        let col = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(caption(cur_name.clone(), p))
            .child(
                menu_item(
                    "pop-ch-rename",
                    Some(PENCIL),
                    "Rename Channel",
                    false,
                    p.text_primary,
                    p,
                )
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.close_popover(cx);
                    view.start_channel_rename(id, &cur_name, cx);
                })),
            )
            .child(
                menu_item(
                    "pop-ch-fx-page",
                    Some(SPARKLES),
                    "Effects & Plugins",
                    false,
                    p.text_primary,
                    p,
                )
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.close_popover(cx);
                    view.open_effects_for_channel(id, cx);
                })),
            )
            .child(
                menu_item(
                    "pop-ch-fx-sheet",
                    Some(SLIDERS),
                    "Quick FX Sheet",
                    false,
                    p.text_primary,
                    p,
                )
                .on_click(cx.listener(move |view, _, _, cx| view.open_fx(id, cx))),
            )
            .child(
                menu_item(
                    "pop-ch-hide",
                    Some(EYE_OFF),
                    "Hide Channel",
                    false,
                    p.text_primary,
                    p,
                )
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.close_popover(cx);
                    view.set_channel_hidden(id, true, cx);
                })),
            )
            .child(
                menu_item(
                    "pop-ch-reset",
                    Some(VOLUME),
                    "Reset Volumes",
                    false,
                    p.text_primary,
                    p,
                )
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.close_popover(cx);
                    view.reset_channel_volumes(id, cx);
                })),
            )
            .child(divider(p))
            .child(
                menu_item(
                    "pop-ch-del",
                    Some(TRASH),
                    "Remove Channel",
                    false,
                    p.danger,
                    p,
                )
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.close_popover(cx);
                    view.delete_channel(id, cx);
                })),
            );
        Some((220.0, 240.0, col))
    }

    fn popover_channel_source(
        &self,
        id: ChannelId,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Option<(f32, f32, Div)> {
        let ch = self.channel(id)?;
        let current = ch.source.clone();
        let tab = self.source_picker_tab;

        let to_apps: ViewAction = Rc::new(|v, cx| {
            v.source_picker_tab = SourcePickerTab::RunningApps;
            v.reset_popover_scroll();
            v.refresh_audio_apps(cx);
            cx.notify();
        });
        let to_devs: ViewAction = Rc::new(|v, cx| {
            v.source_picker_tab = SourcePickerTab::AudioDevices;
            v.reset_popover_scroll();
            cx.notify();
        });

        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(caption(format!("Source · {}", ch.name), p))
                    .when(tab == SourcePickerTab::RunningApps, |d| {
                        d.child(
                            icon_button("pop-src-refresh", REFRESH, p.text_secondary, p)
                                .size(px(24.0))
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.refresh_audio_apps(cx);
                                })),
                        )
                    }),
            )
            .child(segmented(
                "pop-src-tabs",
                vec![
                    (
                        "Running Apps".into(),
                        tab == SourcePickerTab::RunningApps,
                        to_apps,
                    ),
                    (
                        "Audio Devices".into(),
                        tab == SourcePickerTab::AudioDevices,
                        to_devs,
                    ),
                ],
                p,
                cx,
            ));

        match tab {
            SourcePickerTab::RunningApps => {
                col = col.child(text_input(
                    "pop-src-search",
                    TextFieldId::SourceSearch,
                    &self.source_search,
                    "Search running applications...",
                    Some(SEARCH),
                    self.focused_field == Some(TextFieldId::SourceSearch),
                    p,
                    cx,
                ));

                if self.loading_apps && self.audio_apps.is_empty() {
                    col = col.child(gated_skeleton_rows("src-apps", 4, self.apps_nonce, p));
                } else {
                    let apps = filter_audio_apps(&self.audio_apps, &self.source_search);
                    if apps.is_empty() {
                        col = col.child(
                            div()
                                .py(px(16.0))
                                .text_center()
                                .text_size(px(TEXT_CONTROL))
                                .text_color(p.text_muted)
                                .child("No matching running apps."),
                        );
                    } else {
                        for (idx, app) in apps.into_iter().take(28).enumerate() {
                            let proc_name = app.process_name.clone();
                            let pid = app.pid;
                            let checked = matches!(
                                &current,
                                AudioSource::Application { process_name, .. }
                                if process_stem(process_name) == process_stem(&proc_name)
                            );
                            let subtitle = self.window_titles.get(&pid).cloned();
                            col = col.child(
                                app_picker_row(
                                    ElementId::Name(format!("pop-src-app-{idx}").into()),
                                    app,
                                    subtitle,
                                    checked,
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |view, _, _, cx| {
                                        view.close_popover(cx);
                                        view.set_channel_source(
                                            id,
                                            AudioSource::Application {
                                                process_name: proc_name.clone(),
                                                pid: Some(pid),
                                                isolated_device_id: None,
                                                isolated_device_name: None,
                                            },
                                            cx,
                                        );
                                    },
                                )),
                            );
                        }
                    }
                }
            }
            SourcePickerTab::AudioDevices => {
                let inputs = self.devices_in(AudioDirection::Input);
                let outputs = self.devices_in(AudioDirection::Output);
                col = col
                    .child(
                        menu_item(
                            "pop-src-none",
                            None,
                            "No Source (Silent)",
                            matches!(current, AudioSource::None),
                            p.text_secondary,
                            p,
                        )
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.close_popover(cx);
                            view.set_channel_source(id, AudioSource::None, cx);
                        })),
                    )
                    .child(
                        menu_item(
                            "pop-src-def-in",
                            Some(MICROPHONE),
                            "Default Microphone",
                            matches!(current, AudioSource::DefaultInput),
                            p.text_primary,
                            p,
                        )
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.close_popover(cx);
                            view.set_channel_source(id, AudioSource::DefaultInput, cx);
                        })),
                    )
                    .child(
                        menu_item(
                            "pop-src-sys-loop",
                            Some(SPEAKER),
                            "System Audio (All Apps)",
                            matches!(current, AudioSource::DefaultSystemLoopback),
                            p.text_primary,
                            p,
                        )
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.close_popover(cx);
                            view.set_channel_source(id, AudioSource::DefaultSystemLoopback, cx);
                        })),
                    );

                if !inputs.is_empty() {
                    col = col.child(divider(p)).child(caption("Input Devices", p));
                    for (idx, dev) in inputs.iter().enumerate() {
                        let dev_id = dev.id.clone();
                        let active = matches!(
                            &current,
                            AudioSource::InputDevice { device_id } if device_id == &dev_id
                        );
                        col = col.child(
                            menu_item(
                                ElementId::Name(format!("pop-src-in-{idx}").into()),
                                Some(MICROPHONE),
                                dev.name.clone(),
                                active,
                                p.text_primary,
                                p,
                            )
                            .on_click(cx.listener(
                                move |view, _, _, cx| {
                                    view.close_popover(cx);
                                    view.set_channel_source(
                                        id,
                                        AudioSource::InputDevice {
                                            device_id: dev_id.clone(),
                                        },
                                        cx,
                                    );
                                },
                            )),
                        );
                    }
                }

                if !outputs.is_empty() {
                    col = col
                        .child(divider(p))
                        .child(caption("Playback Loopback Devices", p));
                    for (idx, dev) in outputs.iter().enumerate() {
                        let dev_id = dev.id.clone();
                        let active = matches!(
                            &current,
                            AudioSource::LoopbackDevice { device_id } if device_id == &dev_id
                        );
                        col = col.child(
                            menu_item(
                                ElementId::Name(format!("pop-src-loop-{idx}").into()),
                                Some(SPEAKER),
                                dev.name.clone(),
                                active,
                                p.text_primary,
                                p,
                            )
                            .on_click(cx.listener(
                                move |view, _, _, cx| {
                                    view.close_popover(cx);
                                    view.set_channel_source(
                                        id,
                                        AudioSource::LoopbackDevice {
                                            device_id: dev_id.clone(),
                                        },
                                        cx,
                                    );
                                },
                            )),
                        );
                    }
                }
            }
        }

        Some((316.0, 396.0, col))
    }

    fn popover_output_device(
        &self,
        bus: BananaBus,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> (f32, f32, Div) {
        let current = self.state.master.bus(bus).output_device_id.clone();
        let outputs = self.devices_in(AudioDirection::Output);
        let vm = self.is_voicemeeter();
        let title = match (bus, vm) {
            (BananaBus::A1, true) => "My Mix Output (A1)",
            (BananaBus::A2, true) => "Speakers Output (A2)",
            (BananaBus::A3, true) => "Aux Output (A3)",
            (BananaBus::B1, true) => "Stream Output (B1)",
            (BananaBus::B2, true) => "Voice / Rec Output (B2)",
            (BananaBus::A1, false) => "Headset / My Mix Output",
            (BananaBus::A2, false) => "Secondary Speakers Output",
            (BananaBus::A3, false) => "Aux Output",
            (BananaBus::B1, false) => "Stream Mix Output",
            (BananaBus::B2, false) => "Voice / Rec Output",
        };
        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(caption(title, p))
            .child(
                menu_item(
                    "pop-out-default",
                    None,
                    "System default",
                    current.is_none(),
                    p.text_primary,
                    p,
                )
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.close_popover(cx);
                    view.set_bus_device(bus, None, cx);
                })),
            );

        for (idx, dev) in outputs.iter().enumerate() {
            let dev_id = dev.id.clone();
            let active = current.as_deref() == Some(dev_id.as_str());
            col = col.child(
                menu_item(
                    ElementId::Name(format!("pop-out-{idx}").into()),
                    None,
                    dev.name.clone(),
                    active,
                    p.text_primary,
                    p,
                )
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.close_popover(cx);
                    view.set_bus_device(bus, Some(dev_id.clone()), cx);
                })),
            );
        }

        let est_h = (outputs.len() as f32 + 2.0) * 32.0 + 28.0;
        (276.0, est_h.min(360.0), col)
    }

    fn popover_secondary_speakers(&self, p: &Palette, cx: &mut Context<Self>) -> (f32, f32, Div) {
        let current = self.settings.secondary_speakers_device_id.clone();
        let outputs = self.devices_in(AudioDirection::Output);
        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(caption("Secondary Speakers (Dual Output)", p))
            .child(
                menu_item(
                    "pop-sec-none",
                    None,
                    "Disabled (Single Output)",
                    current.is_none(),
                    p.text_secondary,
                    p,
                )
                .on_click(cx.listener(|view, _, _, cx| {
                    view.close_popover(cx);
                    view.set_secondary_speakers_device(None, cx);
                })),
            );

        for (idx, dev) in outputs.iter().enumerate() {
            let dev_id = dev.id.clone();
            let active = current.as_deref() == Some(dev_id.as_str());
            col = col.child(
                menu_item(
                    ElementId::Name(format!("pop-sec-out-{idx}").into()),
                    Some(SPEAKER),
                    dev.name.clone(),
                    active,
                    p.text_primary,
                    p,
                )
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.close_popover(cx);
                    view.set_secondary_speakers_device(Some(dev_id.clone()), cx);
                })),
            );
        }

        let est_h = (outputs.len() as f32 + 2.0) * 32.0 + 28.0;
        (280.0, est_h.min(360.0), col)
    }

    fn popover_voicemeeter_outputs(&self, p: &Palette, cx: &mut Context<Self>) -> (f32, f32, Div) {
        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(caption("Voicemeeter Outputs (A2 / A3 / B2)", p));

        for (bus, icon_data, label) in [
            (BananaBus::A2, SPEAKER, "A2 · Speakers"),
            (BananaBus::A3, SLIDERS, "A3 · Aux Out"),
            (BananaBus::B2, MICROPHONE, "B2 · Voice / Rec"),
        ] {
            let accent = if bus.is_hardware() {
                p.accent
            } else {
                p.success
            };
            col = col.child(
                div()
                    .p(px(8.0))
                    .rounded(px(RADIUS_CONTROL))
                    .bg(p.bg_elevated)
                    .border_1()
                    .border_color(p.bg_subtle)
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(icon(icon_data, 13.0, accent))
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(TEXT_CAPTION))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.text_primary)
                                    .child(label),
                            )
                            .child(self.dock_device_pill(bus, 120.0, p, cx)),
                    )
                    .child(self.bus_fader_row(bus, accent, p, cx)),
            );
        }
        (340.0, 296.0, col)
    }

    fn popover_custom_mix_device(
        &self,
        mix_id: MixId,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Option<(f32, f32, Div)> {
        let mix = self.state.custom_mixes.iter().find(|m| m.id == mix_id)?;
        let current = mix.output_device_id.clone();
        let outputs = self.devices_in(AudioDirection::Output);
        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(caption(format!("{} Output Device", mix.name), p))
            .child(
                menu_item(
                    "pop-cmix-default",
                    None,
                    "System default",
                    current.is_none(),
                    p.text_primary,
                    p,
                )
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.close_popover(cx);
                    view.set_custom_mix_device(mix_id, None, cx);
                })),
            );

        for (idx, dev) in outputs.iter().enumerate() {
            let dev_id = dev.id.clone();
            let active = current.as_deref() == Some(dev_id.as_str());
            col = col.child(
                menu_item(
                    ElementId::Name(format!("pop-cmix-out-{idx}").into()),
                    None,
                    dev.name.clone(),
                    active,
                    p.text_primary,
                    p,
                )
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.close_popover(cx);
                    view.set_custom_mix_device(mix_id, Some(dev_id.clone()), cx);
                })),
            );
        }

        let est_h = (outputs.len() as f32 + 2.0) * 32.0 + 28.0;
        Some((268.0, est_h.min(360.0), col))
    }

    pub(crate) fn render_toasts(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if self.toasts.is_empty() {
            return None;
        }
        let p = self.palette();
        let bottom_offset = if self.mini_mode { 84.0 } else { 86.0 };

        let mut stack = div()
            .absolute()
            .bottom(px(bottom_offset))
            .right(px(16.0))
            .w(px(320.0))
            .flex()
            .flex_col()
            .gap(px(8.0));

        for toast in &self.toasts {
            let id = toast.id;
            let dot = match toast.kind {
                ToastKind::Info => p.accent,
                ToastKind::Success => p.success,
                ToastKind::Error => p.danger,
            };
            stack = stack.child(
                div()
                    .id(ElementId::Name(format!("toast-{id}").into()))
                    .px(px(12.0))
                    .py(px(10.0))
                    .rounded(px(RADIUS_CARD))
                    .bg(opaque(p.bg_elevated))
                    .border_1()
                    .border_color(p.border_subtle)
                    .shadow_lg()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.toasts.retain(|t| t.id != id);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .size(px(8.0))
                            .flex_none()
                            .rounded(px(RADIUS_PILL))
                            .bg(dot),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(TEXT_CONTROL))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text_primary)
                            .child(toast.text.clone()),
                    ),
            );
        }

        Some(stack)
    }
}

fn app_picker_row(
    id: ElementId,
    app: &AudioAppInfo,
    window_title: Option<String>,
    checked: bool,
    p: &Palette,
) -> gpui::Stateful<Div> {
    let meta = window_title
        .filter(|t| !t.eq_ignore_ascii_case(&app.display_name))
        .unwrap_or_else(|| app.process_name.clone());

    div()
        .id(id)
        .w_full()
        .px(px(8.0))
        .py(px(6.0))
        .flex()
        .items_center()
        .gap(px(9.0))
        .rounded(px(RADIUS_CONTROL - 1.0))
        .cursor_pointer()
        .hover(|s| s.bg(p.bg_hover))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(app_icon_badge(&app.process_name, Some(app.pid), 38.0, p))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .truncate()
                                .text_size(px(TEXT_CONTROL))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_primary)
                                .child(app.display_name.clone()),
                        )
                        .when(app.has_active_audio_session, |d| {
                            d.child(
                                div()
                                    .size(px(6.0))
                                    .flex_none()
                                    .rounded(px(RADIUS_PILL))
                                    .bg(p.success),
                            )
                        }),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(10.5))
                        .text_color(p.text_muted)
                        .child(meta),
                ),
        )
        .when(checked, |d| d.child(icon(CHECK, 14.0, p.accent)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, size};

    #[test]
    fn popover_origin_clamps_inside_viewport() {
        let vp = size(px(1280.0), px(780.0));
        assert_eq!(
            clamp_popover_origin(point(px(200.0), px(100.0)), vp, 240.0, 200.0),
            (200.0, 100.0)
        );
        // Right/bottom overflow clamps inside with 8px margin.
        assert_eq!(
            clamp_popover_origin(point(px(1250.0), px(760.0)), vp, 240.0, 200.0),
            (1032.0, 572.0)
        );
        // Negative/tiny coordinates never clip off top-left.
        assert_eq!(
            clamp_popover_origin(point(px(-20.0), px(0.0)), vp, 240.0, 200.0),
            (8.0, 8.0)
        );
    }

    #[test]
    fn audio_app_filter_matches_display_and_exe_names() {
        let apps = vec![
            AudioAppInfo {
                pid: 100,
                process_name: "Spotify.exe".into(),
                display_name: "Spotify".into(),
                has_active_audio_session: true,
            },
            AudioAppInfo {
                pid: 200,
                process_name: "obs64.exe".into(),
                display_name: "OBS Studio".into(),
                has_active_audio_session: false,
            },
        ];
        assert_eq!(filter_audio_apps(&apps, "").len(), 2);
        assert_eq!(filter_audio_apps(&apps, "spot")[0].pid, 100);
        assert_eq!(filter_audio_apps(&apps, "obs64")[0].pid, 200);
        assert!(filter_audio_apps(&apps, "discord").is_empty());
    }
}
