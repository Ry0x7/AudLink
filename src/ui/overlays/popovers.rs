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
use crate::audio::app_routing::{detect_virtual_sink_summary, is_virtual_endpoint};
use crate::domain::models::{
    AudioAppInfo, AudioDeviceInfo, AudioDirection, AudioSource, AuditionTarget, BananaBus,
    ChannelId, ChannelState, MixColumnId, MixId, MixKind, MixerState, OutputBus, PluginDescriptor,
    SpatialMode, MAX_CUSTOM_MIXES,
};
use crate::ui::components::app_avatar::{app_icon_badge, channel_avatar};
use crate::ui::components::controls::{
    button, caption, danger_icon_button, divider, gated_skeleton_rows, icon_button, menu_item,
    primary_button, segmented, segmented_compact, slider, switch, text_input, TextFieldId,
    ViewAction,
};
use crate::ui::design::icons::{
    icon, BROADCAST, CHECK, COFFEE, EYE, EYE_OFF, HEADPHONES, HEART, LINK, MICROPHONE, PENCIL,
    PLUS, REFRESH, ROUTING, SEARCH, SLIDERS, SPARKLES, SPEAKER, STOP_SQUARE, TRASH, UNLINK, VOLUME,
    VOLUME_MUTED, WAVE, WIN_CLOSE,
};
use crate::ui::design::theme::{alpha, modal_shadows, opaque, specular_top_rim, Palette};
use crate::ui::design::tokens::{RADIUS_CARD, RADIUS_CONTROL, RADIUS_PILL};
use crate::ui::design::typography::{tabular_nums, MONO_FONT_FAMILY, TEXT_CAPTION, TEXT_CONTROL};
use crate::ui::model::{
    channel_kind_label, device_display_name, format_db, format_percent, gain_db_to_ratio,
    ADDABLE_KINDS,
};
use crate::ui::pages::channel_card::kind_visual;
use crate::ui::pages::effects::{filter_plugin_catalog, format_pill, PluginFormatFilter};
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

/// Which mix column a `MixMenu` popover targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatrixMixTarget {
    Monitor,
    Stream,
    Custom(MixId),
}

impl MatrixMixTarget {
    pub(crate) const fn to_column_id(self) -> MixColumnId {
        match self {
            Self::Monitor => MixColumnId::Monitor,
            Self::Stream => MixColumnId::Stream,
            Self::Custom(id) => MixColumnId::Custom { id },
        }
    }
}

/// Returns `true` when removing/hiding a mix still leaves at least one visible mix column.
pub(crate) fn can_remove_mix(state: &MixerState) -> bool {
    state.visible_mix_count() > 1
}

/// Filter tab inside the Wave Link-style `ChannelEffects` popover.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EffectsPopoverFilter {
    #[default]
    All,
    BuiltIn,
    Vst3,
    Vst2,
    Clap,
}

impl EffectsPopoverFilter {
    const ALL: [(Self, &'static str); 5] = [
        (Self::All, "All"),
        (Self::BuiltIn, "Built-In"),
        (Self::Vst3, "VST3"),
        (Self::Vst2, "VST2"),
        (Self::Clap, "CLAP"),
    ];
}

/// Audiorist's 9 built-in real-time DSP stages exposed in the `ChannelEffects` popover.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltinEffectKind {
    AntiFeedback,
    RnNoise,
    Eq,
    DeEsser,
    NoiseGate,
    Compressor,
    Limiter,
    Spatial3D,
    ToneAndPan,
}

impl BuiltinEffectKind {
    pub(crate) const ALL: [Self; 9] = [
        Self::AntiFeedback,
        Self::RnNoise,
        Self::Eq,
        Self::DeEsser,
        Self::NoiseGate,
        Self::Compressor,
        Self::Limiter,
        Self::Spatial3D,
        Self::ToneAndPan,
    ];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::AntiFeedback => "Speaker Anti-Feedback",
            Self::RnNoise => "RNNoise",
            Self::Eq => "8-Band EQ",
            Self::DeEsser => "De-Esser",
            Self::NoiseGate => "Noise Gate",
            Self::Compressor => "Compressor",
            Self::Limiter => "Limiter",
            Self::Spatial3D => "Spatial / 8D",
            Self::ToneAndPan => "Tone & Pan",
        }
    }

    pub(crate) const fn subtitle(self) -> &'static str {
        match self {
            Self::AntiFeedback => "Kill speaker howl, echo & mic lag",
            Self::RnNoise => "Neural noise suppression",
            Self::Eq => "Parametric EQ + HPF",
            Self::DeEsser => "Split-band sibilance control",
            Self::NoiseGate => "Silence background floor",
            Self::Compressor => "Smooth vocal dynamics",
            Self::Limiter => "Brickwall peak ceiling",
            Self::Spatial3D => "Binaural 3D / 8D stage",
            Self::ToneAndPan => "2D Intellipan color & pan",
        }
    }

    pub(crate) fn is_enabled(self, ch: &ChannelState) -> bool {
        let d = &ch.dsp_chain;
        match self {
            Self::AntiFeedback => d.anti_feedback.enabled,
            Self::RnNoise => d.noise_suppression.enabled,
            Self::Eq => d.eq.enabled || d.eq.high_pass.enabled,
            Self::DeEsser => d.de_esser.enabled,
            Self::NoiseGate => d.noise_gate.enabled,
            Self::Compressor => d.compressor.enabled,
            Self::Limiter => d.limiter.enabled,
            Self::Spatial3D => d.spatial.mode != SpatialMode::Off,
            Self::ToneAndPan => ch.intellipan.enabled,
        }
    }
}

/// Anchored popover menus shown on the priority-1 deferred layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PopoverKind {
    Menu,
    Add,
    Hidden,
    ChannelMenu(ChannelId),
    ChannelSource(ChannelId),
    ChannelEffects(ChannelId),
    ChannelTrims(ChannelId),
    OutputDevice(BananaBus),
    ListeningMix,
    SecondarySpeakers,
    CustomMixOutputDevice(MixId),
    MixMenu(MatrixMixTarget),
    AddMix,
    Support,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LoopbackConflict {
    ActiveOutput(String),
    InUseBy(String),
}

pub(crate) fn app_in_use_by(
    channels: &[ChannelState],
    process_name: &str,
    exclude_id: Option<ChannelId>,
) -> Option<String> {
    let target = process_stem(process_name);
    if target.is_empty() {
        return None;
    }
    channels.iter().find_map(|ch| {
        if Some(ch.id) == exclude_id {
            return None;
        }
        matches!(
            &ch.source,
            AudioSource::Application { process_name: p, .. }
                if process_stem(p) == target
        )
        .then(|| ch.name.clone())
    })
}

pub(crate) fn input_device_in_use_by(
    channels: &[ChannelState],
    device: &AudioDeviceInfo,
    exclude_id: Option<ChannelId>,
) -> Option<String> {
    let target = device.id.trim();
    if target.is_empty() {
        return None;
    }
    channels.iter().find_map(|ch| {
        if Some(ch.id) == exclude_id {
            return None;
        }
        let matches = match &ch.source {
            AudioSource::InputDevice { device_id } => device_id.trim() == target,
            AudioSource::DefaultInput => device.is_default,
            _ => false,
        };
        matches.then(|| ch.name.clone())
    })
}

pub(crate) fn loopback_conflict(
    state: &MixerState,
    devices: &[AudioDeviceInfo],
    device: &AudioDeviceInfo,
    exclude_id: Option<ChannelId>,
) -> Option<LoopbackConflict> {
    let target = device.id.trim();
    if target.is_empty() {
        return None;
    }
    let default_out_id = devices
        .iter()
        .find(|d| d.direction == AudioDirection::Output && d.is_default)
        .map(|d| d.id.trim());
    let is_default_out = device.is_default || default_out_id == Some(target);

    for bus in BananaBus::ALL {
        let bus_label = match bus {
            BananaBus::A1 => state.master.monitor_display_name().to_owned(),
            BananaBus::A2 => "A2".to_owned(),
            BananaBus::A3 => "A3".to_owned(),
            BananaBus::B1 => state.master.stream_display_name().to_owned(),
            BananaBus::B2 => "B2".to_owned(),
        };
        let explicit = state
            .master
            .bus(bus)
            .output_device_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if explicit == Some(target)
            || (bus == BananaBus::A1 && explicit.is_none() && is_default_out)
        {
            return Some(LoopbackConflict::ActiveOutput(bus_label));
        }
    }

    for mix in &state.custom_mixes {
        if mix
            .output_device_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            == Some(target)
        {
            return Some(LoopbackConflict::ActiveOutput(mix.name.clone()));
        }
    }

    for ch in &state.channels {
        if Some(ch.id) == exclude_id {
            continue;
        }
        match &ch.source {
            AudioSource::LoopbackDevice { device_id } if device_id.trim() == target => {
                return Some(LoopbackConflict::InUseBy(ch.name.clone()));
            }
            AudioSource::DefaultSystemLoopback if is_default_out => {
                return Some(LoopbackConflict::InUseBy(ch.name.clone()));
            }
            _ => {}
        }
    }

    None
}

pub(crate) fn system_loopback_in_use_by(
    channels: &[ChannelState],
    exclude_id: Option<ChannelId>,
) -> Option<String> {
    channels.iter().find_map(|ch| {
        (Some(ch.id) != exclude_id && ch.source == AudioSource::DefaultSystemLoopback)
            .then(|| ch.name.clone())
    })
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

/// Filters built-in DSP stages by query and active `ChannelEffects` popover tab.
pub(crate) fn filter_builtin_effects(
    query: &str,
    filter: EffectsPopoverFilter,
) -> Vec<BuiltinEffectKind> {
    if !matches!(
        filter,
        EffectsPopoverFilter::All | EffectsPopoverFilter::BuiltIn
    ) {
        return Vec::new();
    }
    let q = query.trim().to_ascii_lowercase();
    BuiltinEffectKind::ALL
        .into_iter()
        .filter(|e| {
            q.is_empty()
                || e.label().to_ascii_lowercase().contains(&q)
                || e.subtitle().to_ascii_lowercase().contains(&q)
        })
        .collect()
}

/// Filters installed VST3/VST2/CLAP plugins by query and active `ChannelEffects` popover tab.
pub(crate) fn filter_popover_plugins<'a>(
    catalog: &'a [PluginDescriptor],
    query: &str,
    filter: EffectsPopoverFilter,
) -> Vec<&'a PluginDescriptor> {
    let fmt = match filter {
        EffectsPopoverFilter::BuiltIn => return Vec::new(),
        EffectsPopoverFilter::All => PluginFormatFilter::All,
        EffectsPopoverFilter::Vst3 => PluginFormatFilter::Vst3,
        EffectsPopoverFilter::Vst2 => PluginFormatFilter::Vst2,
        EffectsPopoverFilter::Clap => PluginFormatFilter::Clap,
    };
    filter_plugin_catalog(catalog, query, fmt)
}

/// Vertical edge a popover anchors to (`Top` grows downward, `Bottom` flips cleanly upward).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum VerticalAnchor {
    Top(f32),
    Bottom(f32),
}

/// Viewport-safe placement for an anchored popover.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PopoverPlacement {
    pub(crate) x: f32,
    pub(crate) anchor: VerticalAnchor,
}

/// Clamps a popover inside the viewport with a 16px safety margin on all 4 edges (absorbs
/// Windows' 8px maximized frameless border bleed + 8px breathing room) and flips upward
/// (`VerticalAnchor::Bottom`) whenever placing downward would clip past the bottom edge.
pub(crate) fn clamp_popover_placement(
    at: Point<Pixels>,
    viewport: Size<Pixels>,
    width: f32,
    est_height: f32,
) -> PopoverPlacement {
    const MARGIN: f32 = 16.0;
    let vp_w = f32::from(viewport.width);
    let vp_h = f32::from(viewport.height);
    let x = f32::from(at.x)
        .min((vp_w - width - MARGIN).max(MARGIN))
        .max(MARGIN);
    let y = f32::from(at.y);
    let anchor = if y + est_height + MARGIN > vp_h {
        VerticalAnchor::Bottom((vp_h - y + 6.0).clamp(MARGIN, (vp_h - 140.0).max(MARGIN)))
    } else {
        VerticalAnchor::Top(y.max(MARGIN))
    };
    PopoverPlacement { x, anchor }
}

impl MixerView {
    pub(crate) fn render_popover_layer(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let (kind, at) = self.popover.as_ref()?;
        let at = *at;
        let p = self.palette();
        let dark = self.is_dark();
        let (width, est_h, body) = match kind.clone() {
            PopoverKind::Menu => self.popover_menu(&p, cx),
            PopoverKind::Add => self.popover_add(&p, cx),
            PopoverKind::Hidden => self.popover_hidden(&p, cx),
            PopoverKind::ChannelMenu(id) => self.popover_channel_menu(id, &p, cx)?,
            PopoverKind::ChannelSource(id) => self.popover_channel_source(id, &p, cx)?,
            PopoverKind::ChannelEffects(id) => self.popover_channel_effects(id, &p, cx)?,
            PopoverKind::ChannelTrims(id) => self.popover_channel_trims(id, &p, cx)?,
            PopoverKind::OutputDevice(bus) => self.popover_output_device(bus, &p, cx),
            PopoverKind::ListeningMix => self.popover_listening_mix(&p, cx),
            PopoverKind::SecondarySpeakers => self.popover_secondary_speakers(&p, cx),
            PopoverKind::CustomMixOutputDevice(mix_id) => {
                self.popover_custom_mix_device(mix_id, &p, cx)?
            }
            PopoverKind::MixMenu(target) => self.popover_mix_menu(target, at, &p, cx)?,
            PopoverKind::AddMix => self.popover_add_mix(&p, cx),
            PopoverKind::Support => self.popover_support(&p, cx),
        };
        let viewport = window.viewport_size();
        let vp_h = f32::from(viewport.height);
        let placement = clamp_popover_placement(at, viewport, width, est_h);
        let base_max_h = (vp_h - 32.0).clamp(180.0, 460.0);
        let avail_h = match placement.anchor {
            VerticalAnchor::Top(y) => vp_h - y - 16.0,
            VerticalAnchor::Bottom(b) => vp_h - b - 16.0,
        };
        let card_max_h = base_max_h.min(avail_h.max(140.0));
        let scroll_max_h = (vp_h - 56.0)
            .clamp(140.0, 420.0)
            .min((card_max_h - 24.0).max(116.0));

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
                        .left(px(placement.x))
                        .map(|d| match placement.anchor {
                            VerticalAnchor::Top(y) => d.top(px(y)),
                            VerticalAnchor::Bottom(b) => d.bottom(px(b)),
                        })
                        .w(px(width))
                        .max_h(px(card_max_h))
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
                                .max_h(px(scroll_max_h))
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
                    if self.state.master.voicemeeter_mode {
                        "Reset Potato Workspace"
                    } else {
                        "Reset Wave Link Defaults"
                    },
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
            .child(
                button(
                    "pop-add-auto-separate",
                    Some(ROUTING),
                    if self.separating_apps {
                        "Separating running apps..."
                    } else {
                        "Auto-Separate Running Apps"
                    },
                    p,
                )
                .w_full()
                .justify_center()
                .when(self.separating_apps, |d| d.opacity(0.6))
                .on_click(cx.listener(|view, _, _, cx| {
                    if !view.separating_apps {
                        view.close_popover(cx);
                        view.auto_separate_running_apps(cx);
                    }
                })),
            )
            .child(segmented(
                "pop-add-tabs",
                vec![
                    (
                        "Running Apps (Isolated)".into(),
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
                            let in_use =
                                app_in_use_by(&self.state.channels, &app.process_name, None);
                            let subtitle = self.window_titles.get(&app.pid).cloned();
                            col = col.child(
                                app_picker_row(
                                    ElementId::Name(format!("pop-add-app-{idx}").into()),
                                    app,
                                    subtitle,
                                    false,
                                    in_use.as_deref(),
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |view, _, _, cx| {
                                        if let Some(ch_name) = in_use.as_ref() {
                                            view.push_toast(
                                                format!(
                                                    "{} is already assigned to \"{ch_name}\". Adjust that strip instead of creating a duplicate.",
                                                    app_clone.display_name
                                                ),
                                                ToastKind::Info,
                                                cx,
                                            );
                                            return;
                                        }
                                        view.close_popover(cx);
                                        view.add_channel_from_app(app_clone.clone(), cx);
                                    },
                                )),
                            );
                        }
                    }
                }
                (368.0, 420.0, col)
            }
            AddChannelTab::AudioDevice => {
                let inputs = self.devices_in(AudioDirection::Input);
                let outputs = self.devices_in(AudioDirection::Output);
                let sys_in_use = system_loopback_in_use_by(&self.state.channels, None);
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
                        .when_some(sys_in_use.as_deref(), |d, ch_name| {
                            d.opacity(0.55)
                                .child(conflict_pill(format!("In use · {ch_name}"), false, p))
                        })
                        .on_click(cx.listener(move |view, _, _, cx| {
                            if let Some(ch_name) = sys_in_use.as_ref() {
                                view.push_toast(
                                    format!(
                                        "\"{ch_name}\" already captures System Audio. Adding another System loopback repeats audio; pick a running App or use Auto-Separate Running Apps."
                                    ),
                                    ToastKind::Info,
                                    cx,
                                );
                                return;
                            }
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
                    col = col
                        .child(divider(p))
                        .child(caption("Hardware Inputs (Mic / Line)", p));
                    for (idx, dev) in inputs.iter().enumerate() {
                        let dev_id = dev.id.clone();
                        let name = dev.name.clone();
                        let in_use = input_device_in_use_by(&self.state.channels, dev, None);
                        col = col.child(
                            menu_item(
                                ElementId::Name(format!("pop-add-in-{idx}").into()),
                                Some(MICROPHONE),
                                name.clone(),
                                false,
                                p.text_primary,
                                p,
                            )
                            .when_some(in_use.as_deref(), |d, ch_name| {
                                d.child(conflict_pill(format!("In use · {ch_name}"), false, p))
                            })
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
                        .child(caption("Virtual / Playback Loopback", p));
                    for (idx, dev) in outputs.iter().enumerate() {
                        let dev_id = dev.id.clone();
                        let name = dev.name.clone();
                        let conflict = loopback_conflict(&self.state, &self.devices, dev, None);
                        col = col.child(
                            menu_item(
                                ElementId::Name(format!("pop-add-out-{idx}").into()),
                                Some(SPEAKER),
                                name.clone(),
                                false,
                                p.text_primary,
                                p,
                            )
                            .when_some(conflict.as_ref(), |d, c| {
                                let (pill_lbl, is_warn) = match c {
                                    LoopbackConflict::ActiveOutput(bus) => {
                                        (format!("Active Output · {bus}"), true)
                                    }
                                    LoopbackConflict::InUseBy(ch) => {
                                        (format!("In use · {ch}"), false)
                                    }
                                };
                                d.opacity(0.55).child(conflict_pill(pill_lbl, is_warn, p))
                            })
                            .on_click(cx.listener(
                                move |view, _, _, cx| {
                                    if let Some(c) = conflict.as_ref() {
                                        let msg = match c {
                                            LoopbackConflict::ActiveOutput(bus) => format!(
                                                "\"{name}\" is already active output {bus}. Capturing an active output causes feedback and repeated audio — pick a running App instead."
                                            ),
                                            LoopbackConflict::InUseBy(ch) => format!(
                                                "\"{ch}\" already captures \"{name}\". Reusing one playback interface across multiple channels repeats the same audio — pick a running App or use Auto-Separate."
                                            ),
                                        };
                                        view.push_toast(msg, ToastKind::Info, cx);
                                        return;
                                    }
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
                (368.0, 420.0, col)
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
                (368.0, 380.0, col)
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
                            .text_color(p.text_accent)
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
        let field_id = TextFieldId::ChannelRename(id);

        let col = div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(caption(format!("Channel · {cur_name}"), p))
            .child(
                div()
                    .px(px(4.0))
                    .pb(px(2.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().flex_1().min_w(px(0.0)).child(text_input(
                        "pop-ch-ren",
                        field_id,
                        &self.rename_draft,
                        "Rename channel...",
                        Some(PENCIL),
                        self.focused_field == Some(field_id),
                        p,
                        cx,
                    )))
                    .child(
                        primary_button("pop-ch-ren-save", "Save", p)
                            .h(px(28.0))
                            .px(px(10.0))
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.commit_channel_rename(id, cx);
                            })),
                    ),
            )
            .child(divider(p))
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
        Some((264.0, 256.0, col))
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
                        "Running Apps (Isolated)".into(),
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
                            let display_name = app.display_name.clone();
                            let pid = app.pid;
                            let checked = matches!(
                                &current,
                                AudioSource::Application { process_name, .. }
                                if process_stem(process_name) == process_stem(&proc_name)
                            );
                            let in_use = app_in_use_by(&self.state.channels, &proc_name, Some(id));
                            let subtitle = self.window_titles.get(&pid).cloned();
                            col = col.child(
                                app_picker_row(
                                    ElementId::Name(format!("pop-src-app-{idx}").into()),
                                    app,
                                    subtitle,
                                    checked,
                                    in_use.as_deref(),
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |view, _, _, cx| {
                                        if let Some(ch_name) = in_use.as_ref() {
                                            view.push_toast(
                                                format!(
                                                    "{display_name} is already assigned to \"{ch_name}\". Adjust that strip instead of duplicating it here."
                                                ),
                                                ToastKind::Info,
                                                cx,
                                            );
                                            return;
                                        }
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
                let sys_isolated = self.system_loopback_is_isolated();
                let inputs = self.devices_in(AudioDirection::Input);
                let outputs = self.devices_in(AudioDirection::Output);
                let sys_active = matches!(current, AudioSource::DefaultSystemLoopback);
                let sys_in_use = system_loopback_in_use_by(&self.state.channels, Some(id));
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
                            if sys_isolated {
                                "System Audio (Isolated Default)"
                            } else {
                                "System Audio (All Apps · Unisolated)"
                            },
                            sys_active,
                            p.text_primary,
                            p,
                        )
                        .when_some(sys_in_use.as_deref(), |d, ch_name| {
                            d.when(!sys_active, |el| el.opacity(0.55))
                                .child(conflict_pill(format!("In use · {ch_name}"), false, p))
                        })
                        .on_click(cx.listener(move |view, _, _, cx| {
                            if let Some(ch_name) = sys_in_use.as_ref() {
                                if !sys_active {
                                    view.push_toast(
                                        format!(
                                            "\"{ch_name}\" already captures System Audio. Assigning a second System loopback repeats audio; pick a running App instead."
                                        ),
                                        ToastKind::Info,
                                        cx,
                                    );
                                    return;
                                }
                            }
                            view.close_popover(cx);
                            view.set_channel_source(id, AudioSource::DefaultSystemLoopback, cx);
                        })),
                    );
                let isolate_sink = (!sys_isolated)
                    .then(|| detect_virtual_sink_summary(&self.devices).recommended_system_output)
                    .flatten();
                if let Some((sink, _)) = isolate_sink {
                    col = col.child(
                        menu_item(
                            "pop-src-sys-isolate",
                            Some(SPARKLES),
                            format!("Isolate System → {}", sink.name),
                            false,
                            p.accent,
                            p,
                        )
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.close_popover(cx);
                            view.isolate_system_audio(sink.id.clone(), sink.name.clone(), cx);
                        })),
                    );
                }

                if !inputs.is_empty() {
                    col = col
                        .child(divider(p))
                        .child(caption("Hardware Inputs (Mic / Line)", p));
                    for (idx, dev) in inputs.iter().enumerate() {
                        let dev_id = dev.id.clone();
                        let active = matches!(
                            &current,
                            AudioSource::InputDevice { device_id } if device_id == &dev_id
                        );
                        let in_use = input_device_in_use_by(&self.state.channels, dev, Some(id));
                        col = col.child(
                            menu_item(
                                ElementId::Name(format!("pop-src-in-{idx}").into()),
                                Some(MICROPHONE),
                                dev.name.clone(),
                                active,
                                p.text_primary,
                                p,
                            )
                            .when_some(in_use.as_deref(), |d, ch_name| {
                                d.child(conflict_pill(format!("In use · {ch_name}"), false, p))
                            })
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
                        .child(caption("Virtual / Playback Loopback", p));
                    for (idx, dev) in outputs.iter().enumerate() {
                        let dev_id = dev.id.clone();
                        let dev_name = dev.name.clone();
                        let active = matches!(
                            &current,
                            AudioSource::LoopbackDevice { device_id } if device_id == &dev_id
                        );
                        let conflict = loopback_conflict(&self.state, &self.devices, dev, Some(id));
                        col = col.child(
                            menu_item(
                                ElementId::Name(format!("pop-src-loop-{idx}").into()),
                                Some(SPEAKER),
                                dev_name.clone(),
                                active,
                                p.text_primary,
                                p,
                            )
                            .when_some(conflict.as_ref(), |d, c| {
                                let (pill_lbl, is_warn) = match c {
                                    LoopbackConflict::ActiveOutput(bus) => {
                                        (format!("Active Output · {bus}"), true)
                                    }
                                    LoopbackConflict::InUseBy(ch) => {
                                        (format!("In use · {ch}"), false)
                                    }
                                };
                                d.when(!active, |el| el.opacity(0.55))
                                    .child(conflict_pill(pill_lbl, is_warn, p))
                            })
                            .on_click(cx.listener(
                                move |view, _, _, cx| {
                                    if let Some(c) = conflict.as_ref() {
                                        let msg = match c {
                                            LoopbackConflict::ActiveOutput(bus) => format!(
                                                "\"{dev_name}\" is already active output {bus}. Capturing an active output causes feedback and repeated audio — pick a running App instead."
                                            ),
                                            LoopbackConflict::InUseBy(ch) => format!(
                                                "\"{ch}\" already captures \"{dev_name}\". Reusing one playback interface across multiple channels repeats the same audio — pick a running App instead."
                                            ),
                                        };
                                        view.push_toast(msg, ToastKind::Info, cx);
                                        return;
                                    }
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

        Some((356.0, 396.0, col))
    }

    fn popover_output_device(
        &self,
        bus: BananaBus,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> (f32, f32, Div) {
        let current = self.state.master.bus(bus).output_device_id.clone();
        let outputs = self.devices_in(AudioDirection::Output);
        let title: SharedString = match bus {
            BananaBus::A1 => format!("{} Output", self.state.master.monitor_display_name()).into(),
            BananaBus::A2 => "Secondary Speakers Output".into(),
            BananaBus::A3 => "Aux Output".into(),
            BananaBus::B1 => format!("{} Output", self.state.master.stream_display_name()).into(),
            BananaBus::B2 => "Voice / Rec Output".into(),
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

        let hw_outputs: Vec<_> = outputs.iter().filter(|d| !is_virtual_endpoint(d)).collect();
        let virt_outputs: Vec<_> = outputs.iter().filter(|d| is_virtual_endpoint(d)).collect();

        if !hw_outputs.is_empty() {
            col = col.child(caption("Hardware Outputs", p));
            for (idx, dev) in hw_outputs.iter().enumerate() {
                let dev_id = dev.id.clone();
                let active = current.as_deref() == Some(dev_id.as_str());
                col = col.child(
                    menu_item(
                        ElementId::Name(format!("pop-out-hw-{idx}").into()),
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
        }
        if !virt_outputs.is_empty() {
            if !hw_outputs.is_empty() {
                col = col.child(divider(p));
            }
            col = col.child(caption("Virtual Cables", p));
            for (idx, dev) in virt_outputs.iter().enumerate() {
                let dev_id = dev.id.clone();
                let active = current.as_deref() == Some(dev_id.as_str());
                col = col.child(
                    menu_item(
                        ElementId::Name(format!("pop-out-virt-{idx}").into()),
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
        }

        let sections = usize::from(!hw_outputs.is_empty()) + usize::from(!virt_outputs.is_empty());
        let est_h = (outputs.len() as f32 + 2.0) * 32.0 + (sections as f32) * 24.0 + 24.0;
        (288.0, est_h.min(380.0), col)
    }

    fn popover_listening_mix(&self, p: &Palette, cx: &mut Context<Self>) -> (f32, f32, Div) {
        let active = self
            .state
            .master
            .effective_audition_target(&self.state.custom_mixes);
        let outputs = self.devices_in(AudioDirection::Output);
        let ordered = self.state.ordered_visible_mix_columns();
        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(caption("Listening To Mix", p));

        for (idx, mix_col) in ordered.iter().copied().enumerate() {
            let (target, name, device_name, glyph, tint) = match mix_col {
                MixColumnId::Monitor => (
                    AuditionTarget::Monitor,
                    self.state.master.monitor_display_name().to_owned(),
                    device_display_name(
                        self.state
                            .master
                            .bus(BananaBus::A1)
                            .output_device_id
                            .as_deref(),
                        &outputs,
                        "System default",
                    ),
                    HEADPHONES,
                    p.text_accent,
                ),
                MixColumnId::Stream => (
                    AuditionTarget::Stream,
                    self.state.master.stream_display_name().to_owned(),
                    device_display_name(
                        self.state
                            .master
                            .bus(BananaBus::B1)
                            .output_device_id
                            .as_deref(),
                        &outputs,
                        "System default",
                    ),
                    BROADCAST,
                    p.success,
                ),
                MixColumnId::Custom { id } => {
                    let Some(mix) = self.state.custom_mixes.iter().find(|m| m.id == id) else {
                        continue;
                    };
                    (
                        AuditionTarget::Custom { id },
                        mix.name.clone(),
                        device_display_name(
                            mix.output_device_id.as_deref(),
                            &outputs,
                            "System default",
                        ),
                        SLIDERS,
                        p.text_secondary,
                    )
                }
            };
            let selected = active == target;
            col = col.child(
                div()
                    .id(ElementId::Name(format!("pop-listen-mix-{idx}").into()))
                    .w_full()
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .when(selected, |d| d.bg(alpha(p.accent, 0.14)))
                    .hover(|s| s.bg(p.bg_hover))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.close_popover(cx);
                        view.set_audition_target(target, cx);
                    }))
                    .child(icon(glyph, 15.0, tint))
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
                                    .font_weight(if selected {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .text_color(p.text_primary)
                                    .child(name),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(TEXT_CAPTION))
                                    .text_color(p.text_muted)
                                    .child(device_name),
                            ),
                    )
                    .when(selected, |d| d.child(icon(CHECK, 14.0, p.accent))),
            );
        }

        let both_selected = active == AuditionTarget::Both;
        col = col.child(divider(p)).child(
            menu_item(
                "pop-listen-both",
                Some(VOLUME),
                format!(
                    "Both ({} + {})",
                    self.state.master.monitor_display_name(),
                    self.state.master.stream_display_name()
                ),
                both_selected,
                p.text_primary,
                p,
            )
            .on_click(cx.listener(|view, _, _, cx| {
                view.close_popover(cx);
                view.set_audition_target(AuditionTarget::Both, cx);
            })),
        );

        let est_h = (ordered.len() as f32) * 44.0 + 76.0;
        (292.0, est_h.min(380.0), col)
    }

    fn popover_secondary_speakers(&self, p: &Palette, cx: &mut Context<Self>) -> (f32, f32, Div) {
        let current = self
            .state
            .master
            .a2
            .output_device_id
            .as_deref()
            .filter(|id| !id.trim().is_empty())
            .or_else(|| {
                self.settings
                    .secondary_speakers_device_id
                    .as_deref()
                    .filter(|id| !id.trim().is_empty())
            })
            .map(str::to_owned);
        let primary_id = self.resolved_primary_output_id().map(str::to_owned);
        let primary_label = self.state.master.monitor_display_name().to_owned();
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
            let is_primary = primary_id.as_deref() == Some(dev_id.as_str());
            let label = if is_primary {
                format!("{} (same as {primary_label})", dev.name)
            } else {
                dev.name.clone()
            };
            col = col.child(
                menu_item(
                    ElementId::Name(format!("pop-sec-out-{idx}").into()),
                    Some(SPEAKER),
                    label,
                    active,
                    if is_primary {
                        p.text_muted
                    } else {
                        p.text_primary
                    },
                    p,
                )
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.close_popover(cx);
                    view.set_secondary_speakers_device(Some(dev_id.clone()), cx);
                })),
            );
        }

        let est_h = (outputs.len() as f32 + 2.0) * 32.0 + 28.0;
        (308.0, est_h.min(360.0), col)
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
        let want_virtual = mix.kind == MixKind::Virtual;
        let matching: Vec<_> = outputs
            .iter()
            .filter(|d| is_virtual_endpoint(d) == want_virtual)
            .collect();
        let display_list: Vec<_> = if matching.is_empty() {
            outputs.iter().collect()
        } else {
            let mut list = matching;
            if let Some(cur_id) = current.as_deref() {
                if !list.iter().any(|d| d.id == cur_id) {
                    if let Some(cur_dev) = outputs.iter().find(|d| d.id == cur_id) {
                        list.insert(0, cur_dev);
                    }
                }
            }
            list
        };
        let header = match mix.kind {
            MixKind::Hardware => format!("{} · Hardware Outputs", mix.name),
            MixKind::Virtual => format!("{} · Virtual Cables", mix.name),
        };
        let has_device = current
            .as_deref()
            .map(str::trim)
            .is_some_and(|s| !s.is_empty());
        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(caption(header, p))
            .child(
                menu_item(
                    "pop-cmix-default",
                    None,
                    "System default",
                    !has_device,
                    p.text_primary,
                    p,
                )
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.close_popover(cx);
                    view.set_custom_mix_device(mix_id, None, cx);
                })),
            );

        for (idx, dev) in display_list.iter().enumerate() {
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

        let can_remove = can_remove_mix(&self.state);
        col = col.child(divider(p)).child(
            menu_item(
                "pop-cmix-remove",
                Some(TRASH),
                "Remove Mix",
                false,
                if can_remove { p.danger } else { p.text_muted },
                p,
            )
            .when(!can_remove, |d| d.opacity(0.45))
            .on_click(cx.listener(move |view, _, _, cx| {
                if !can_remove {
                    return;
                }
                view.close_popover(cx);
                view.delete_custom_mix(mix_id, cx);
            })),
        );

        let est_h = (display_list.len() as f32 + 3.0) * 32.0 + 40.0;
        Some((284.0, est_h.min(404.0), col))
    }

    fn popover_mix_menu(
        &self,
        target: MatrixMixTarget,
        at: Point<Pixels>,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Option<(f32, f32, Div)> {
        let outputs = self.devices_in(AudioDirection::Output);
        let (name, device_name, field_id, device_popover) = match target {
            MatrixMixTarget::Monitor => (
                self.state.master.monitor_display_name().to_owned(),
                device_display_name(
                    self.state
                        .master
                        .bus(BananaBus::A1)
                        .output_device_id
                        .as_deref(),
                    &outputs,
                    "System default",
                ),
                TextFieldId::BuiltinMixRename(OutputBus::Monitor),
                PopoverKind::OutputDevice(BananaBus::A1),
            ),
            MatrixMixTarget::Stream => (
                self.state.master.stream_display_name().to_owned(),
                device_display_name(
                    self.state
                        .master
                        .bus(BananaBus::B1)
                        .output_device_id
                        .as_deref(),
                    &outputs,
                    "System default",
                ),
                TextFieldId::BuiltinMixRename(OutputBus::Stream),
                PopoverKind::OutputDevice(BananaBus::B1),
            ),
            MatrixMixTarget::Custom(id) => {
                let mix = self.state.custom_mixes.iter().find(|m| m.id == id)?;
                (
                    mix.name.clone(),
                    crate::ui::layout::master_dock::custom_mix_device_label(
                        mix.output_device_id.as_deref(),
                        &outputs,
                    ),
                    TextFieldId::MixRename(id),
                    PopoverKind::CustomMixOutputDevice(id),
                )
            }
        };

        let can_remove = can_remove_mix(&self.state);

        let col = div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(caption(format!("Mix · {name}"), p))
            .child(
                div()
                    .px(px(4.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().flex_1().min_w(px(0.0)).child(text_input(
                        "pop-mix-ren",
                        field_id,
                        &self.rename_draft,
                        "Rename mix...",
                        Some(PENCIL),
                        self.focused_field == Some(field_id),
                        p,
                        cx,
                    )))
                    .child(
                        primary_button("pop-mix-ren-save", "Save", p)
                            .h(px(28.0))
                            .px(px(10.0))
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.commit_mix_popover_rename(target, cx);
                            })),
                    ),
            )
            .child(divider(p))
            .child(
                menu_item(
                    "pop-mix-device",
                    Some(SPEAKER),
                    format!("Output Device · {device_name}"),
                    false,
                    p.text_primary,
                    p,
                )
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.open_popover(device_popover.clone(), at, cx);
                })),
            )
            .child(divider(p))
            .child(
                menu_item(
                    "pop-mix-remove",
                    Some(TRASH),
                    "Remove Mix",
                    false,
                    if can_remove { p.danger } else { p.text_muted },
                    p,
                )
                .when(!can_remove, |d| d.opacity(0.45))
                .on_click(cx.listener(move |view, _, _, cx| {
                    if !can_remove {
                        return;
                    }
                    view.close_popover(cx);
                    match target {
                        MatrixMixTarget::Monitor => {
                            view.set_builtin_mix_visible(OutputBus::Monitor, false, cx)
                        }
                        MatrixMixTarget::Stream => {
                            view.set_builtin_mix_visible(OutputBus::Stream, false, cx)
                        }
                        MatrixMixTarget::Custom(id) => view.delete_custom_mix(id, cx),
                    }
                })),
            );

        Some((284.0, 232.0, col))
    }

    fn popover_add_mix(&self, p: &Palette, cx: &mut Context<Self>) -> (f32, f32, Div) {
        let at_limit = self.state.custom_mixes.len() >= MAX_CUSTOM_MIXES;
        let kind_hw: ViewAction = Rc::new(|v, cx| {
            v.new_mix_kind = MixKind::Hardware;
            cx.notify();
        });
        let kind_virt: ViewAction = Rc::new(|v, cx| {
            v.new_mix_kind = MixKind::Virtual;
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
                    .child(caption("Add Mix", p))
                    .child(
                        div()
                            .pr(px(8.0))
                            .text_size(px(10.5))
                            .font_family(MONO_FONT_FAMILY)
                            .font_features(tabular_nums())
                            .text_color(p.text_muted)
                            .child(format!(
                                "{}/{}",
                                self.state.custom_mixes.len(),
                                MAX_CUSTOM_MIXES
                            )),
                    ),
            )
            .child(text_input(
                "pop-add-mix-name",
                TextFieldId::NewMixName,
                &self.new_mix_name_draft,
                "e.g. IEM Audio, Speaker, Mic",
                Some(PLUS),
                self.focused_field == Some(TextFieldId::NewMixName),
                p,
                cx,
            ))
            .child(segmented(
                "pop-add-mix-kind",
                vec![
                    (
                        "Hardware".into(),
                        self.new_mix_kind == MixKind::Hardware,
                        kind_hw,
                    ),
                    (
                        "Virtual".into(),
                        self.new_mix_kind == MixKind::Virtual,
                        kind_virt,
                    ),
                ],
                p,
                cx,
            ))
            .child(
                primary_button("pop-add-mix-create", "Create Mix", p)
                    .w_full()
                    .h(px(28.0))
                    .when(at_limit, |d| d.opacity(0.45))
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if !at_limit {
                            view.create_mix_from_draft(cx);
                        }
                    })),
            );

        let hide_mon = self.state.master.hide_monitor_mix;
        let hide_str = self.state.master.hide_stream_mix;
        if hide_mon || hide_str {
            col = col
                .child(divider(p))
                .child(caption("Restore Built-In Mix", p));
            if hide_mon {
                let label = format!("Restore {}", self.state.master.monitor_display_name());
                col = col.child(
                    menu_item(
                        "pop-restore-mon",
                        Some(HEADPHONES),
                        label,
                        false,
                        p.text_accent,
                        p,
                    )
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.close_popover(cx);
                        view.set_builtin_mix_visible(OutputBus::Monitor, true, cx);
                    })),
                );
            }
            if hide_str {
                let label = format!("Restore {}", self.state.master.stream_display_name());
                col = col.child(
                    menu_item(
                        "pop-restore-str",
                        Some(BROADCAST),
                        label,
                        false,
                        p.success,
                        p,
                    )
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.close_popover(cx);
                        view.set_builtin_mix_visible(OutputBus::Stream, true, cx);
                    })),
                );
            }
        }

        let est_h = 176.0
            + if hide_mon || hide_str { 32.0 } else { 0.0 }
            + if hide_mon { 34.0 } else { 0.0 }
            + if hide_str { 34.0 } else { 0.0 };
        (288.0, est_h, col)
    }

    fn popover_channel_effects(
        &self,
        id: ChannelId,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Option<(f32, f32, Div)> {
        let ch = self.channel(id)?.clone();
        let fx_master_on = !ch.dsp_chain.dsp_bypass;

        // Header: `Audio Effects · <Channel>` + master Bypass All switch + `Full FX ->`
        let header = div()
            .px(px(4.0))
            .pb(px(4.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(TEXT_CONTROL))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.text_primary)
                    .child(format!("Audio Effects · {}", ch.name)),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(switch(
                        "pop-fx-master",
                        fx_master_on,
                        p.accent,
                        p,
                        cx,
                        move |view, cx| view.toggle_fx_bypass(id, cx),
                    ))
                    .child(
                        button("pop-fx-full", None, "Full FX →", p)
                            .h(px(24.0))
                            .px(px(8.0))
                            .text_size(px(TEXT_CAPTION))
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.close_popover(cx);
                                view.open_effects_for_channel(id, cx);
                            })),
                    ),
            );

        // Active Chain Section: enabled built-in DSP stages + loaded VST3/VST2/CLAP slots
        let active_builtins: Vec<BuiltinEffectKind> = BuiltinEffectKind::ALL
            .into_iter()
            .filter(|k| k.is_enabled(&ch))
            .collect();

        let mut active_col = div().flex().flex_col().gap(px(4.0));
        if active_builtins.is_empty() && ch.plugins.is_empty() {
            active_col = active_col.child(
                div()
                    .px(px(10.0))
                    .py(px(10.0))
                    .rounded(px(RADIUS_CONTROL))
                    .bg(p.bg_inset)
                    .text_size(px(TEXT_CAPTION))
                    .text_color(p.text_muted)
                    .child("No effects active — add built-in DSP or VST3/VST2/CLAP plugins below"),
            );
        } else {
            for kind in active_builtins {
                active_col = active_col.child(
                    div()
                        .id(ElementId::Name(format!("pop-fx-act-{kind:?}").into()))
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(RADIUS_CONTROL - 1.0))
                        .bg(p.bg_inset)
                        .when(!fx_master_on, |d| d.opacity(0.55))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(dsp_badge(p))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_size(px(TEXT_CONTROL))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_primary)
                                .child(kind.label()),
                        )
                        .child(switch(
                            ElementId::Name(format!("pop-fx-sw-{kind:?}").into()),
                            true,
                            p.accent,
                            p,
                            cx,
                            move |view, cx| view.set_builtin_effect_enabled(id, kind, false, cx),
                        )),
                );
            }

            for slot in &ch.plugins {
                let slot_id = slot.slot_id;
                active_col = active_col.child(
                    div()
                        .id(ElementId::Name(format!("pop-fx-plug-{slot_id}").into()))
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(RADIUS_CONTROL - 1.0))
                        .bg(p.bg_inset)
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(switch(
                            ElementId::Name(format!("pop-fx-pen-{slot_id}").into()),
                            slot.enabled,
                            p.accent,
                            p,
                            cx,
                            move |view, cx| view.toggle_channel_plugin(id, slot_id, cx),
                        ))
                        .child(format_pill(slot.format, p))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_size(px(TEXT_CONTROL))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if slot.enabled {
                                    p.text_primary
                                } else {
                                    p.text_muted
                                })
                                .child(slot.name.clone()),
                        )
                        .child(
                            button(
                                ElementId::Name(format!("pop-fx-pui-{slot_id}").into()),
                                None,
                                "UI",
                                p,
                            )
                            .h(px(22.0))
                            .px(px(7.0))
                            .text_size(px(10.5))
                            .on_click(cx.listener(
                                move |view, _, _, cx| {
                                    view.open_plugin_editor(id, slot_id, cx);
                                },
                            )),
                        )
                        .child(
                            danger_icon_button(
                                ElementId::Name(format!("pop-fx-prm-{slot_id}").into()),
                                WIN_CLOSE,
                                p.text_muted,
                                p,
                            )
                            .size(px(22.0))
                            .on_click(cx.listener(
                                move |view, _, _, cx| {
                                    view.remove_channel_plugin(id, slot_id, cx);
                                },
                            )),
                        ),
                );
            }
        }

        // `+ Add Effect / Plugin` section: filter tabs + search + Scan button + catalog rows
        let filter = self.effects_popover_filter;
        let filter_items: Vec<(SharedString, bool, ViewAction)> = EffectsPopoverFilter::ALL
            .into_iter()
            .map(|(f, lbl)| {
                let action: ViewAction = Rc::new(move |v, cx| {
                    v.effects_popover_filter = f;
                    cx.notify();
                });
                (lbl.into(), filter == f, action)
            })
            .collect();

        let catalog = self.plugin_catalog.as_deref().unwrap_or(&[]);
        let matching_builtins = filter_builtin_effects(&self.plugin_search, filter);
        let matching_plugins = filter_popover_plugins(catalog, &self.plugin_search, filter);

        let mut add_rows = div().flex().flex_col().gap(px(3.0));
        for kind in &matching_builtins {
            let k = *kind;
            let active = k.is_enabled(&ch);
            add_rows = add_rows.child(
                div()
                    .id(ElementId::Name(format!("pop-fx-add-{k:?}").into()))
                    .w_full()
                    .px(px(8.0))
                    .py(px(5.0))
                    .rounded(px(RADIUS_CONTROL - 1.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(p.bg_hover))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if !active {
                            view.set_builtin_effect_enabled(id, k, true, cx);
                        }
                    }))
                    .child(dsp_badge(p))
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
                                    .child(k.label()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(10.0))
                                    .text_color(p.text_muted)
                                    .child(k.subtitle()),
                            ),
                    )
                    .child(if active {
                        icon(CHECK, 14.0, p.success)
                    } else {
                        icon(PLUS, 14.0, p.accent)
                    }),
            );
        }

        if self.scanning_plugins && filter != EffectsPopoverFilter::BuiltIn {
            add_rows = add_rows.child(gated_skeleton_rows("pop-fx-scan", 3, self.scan_nonce, p));
        } else {
            for (idx, desc) in matching_plugins.iter().take(40).enumerate() {
                let plugin_clone = (*desc).clone();
                add_rows = add_rows.child(
                    div()
                        .id(ElementId::Name(format!("pop-fx-cat-{idx}").into()))
                        .w_full()
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(RADIUS_CONTROL - 1.0))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(p.bg_hover))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.add_channel_plugin(id, plugin_clone.clone(), cx);
                        }))
                        .child(format_pill(desc.format, p))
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
                                        .child(desc.name.clone()),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(10.0))
                                        .text_color(p.text_muted)
                                        .child(desc.vendor.clone()),
                                ),
                        )
                        .child(icon(PLUS, 14.0, p.accent)),
                );
            }

            if matching_builtins.is_empty() && matching_plugins.is_empty() {
                add_rows = add_rows.child(
                    div()
                        .py(px(12.0))
                        .text_center()
                        .text_size(px(TEXT_CAPTION))
                        .text_color(p.text_muted)
                        .child(if catalog.is_empty() {
                            "No VST3/VST2/CLAP plugins found. Click refresh to scan."
                        } else {
                            "No matching effects or plugins."
                        }),
                );
            }
        }

        let col = div()
            .flex()
            .flex_col()
            .gap(px(5.0))
            .child(header)
            .child(caption("Active Chain", p))
            .child(active_col)
            .child(divider(p))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(caption("+ Add Effect / Plugin", p))
                    .child(
                        icon_button("pop-fx-scan", REFRESH, p.text_secondary, p)
                            .size(px(24.0))
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.scan_plugins_async(cx);
                            })),
                    ),
            )
            .child(segmented_compact("pop-fx-filter", filter_items, p, cx))
            .child(text_input(
                "pop-fx-search",
                TextFieldId::PluginSearch,
                &self.plugin_search,
                "Search effects or plugins...",
                Some(SEARCH),
                self.focused_field == Some(TextFieldId::PluginSearch),
                p,
                cx,
            ))
            .child(add_rows);

        Some((360.0, 440.0, col))
    }

    /// On-demand per-mix trims & mute popover for Console strips (Vertical & Horizontal):
    /// adjusts individual send gains, per-mix mutes, routing, Link Faders, and 0 dB reset
    /// without cluttering the channel strip with stacked faders.
    fn popover_channel_trims(
        &self,
        id: ChannelId,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Option<(f32, f32, Div)> {
        let ch = self.channel(id)?.clone();
        let pro = self.is_pro();
        let visible_mixes = self.state.ordered_visible_mix_columns();

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .px(px(2.0))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .child(channel_avatar(&ch, 24.0, p))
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
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.text_primary)
                                    .child(ch.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(p.text_muted)
                                    .child("Per-Mix Sends & Trims"),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        icon_button(
                            "pop-trims-link",
                            if ch.linked_faders { LINK } else { UNLINK },
                            if ch.linked_faders {
                                p.accent
                            } else {
                                p.text_muted
                            },
                            p,
                        )
                        .size(px(24.0))
                        .when(ch.linked_faders, |d| d.bg(alpha(p.accent, 0.14)))
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.toggle_channel_link(id, cx);
                        })),
                    )
                    .child(
                        button("pop-trims-reset", None, "0 dB", p)
                            .h(px(24.0))
                            .px(px(8.0))
                            .text_size(px(10.5))
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.reset_channel_volumes(id, cx);
                            })),
                    ),
            );

        let mut rows = div().flex().flex_col().gap(px(6.0));
        for &col in &visible_mixes {
            let (lbl, glyph, accent, tag) = self.mix_column_meta(col, p);
            let routed = ch.is_routed_to_mix(col);
            let muted = ch.is_muted_in_mix(col);
            let gain = ch.mix_gain_db(col);
            let readout = if pro {
                format_db(gain)
            } else {
                format_percent(gain)
            };

            let route_btn = div()
                .id(ElementId::Name(format!("pop-trim-rt-{tag}").into()))
                .w(px(86.0))
                .h(px(26.0))
                .px(px(7.0))
                .flex_none()
                .overflow_hidden()
                .flex()
                .items_center()
                .gap(px(5.0))
                .rounded(px(RADIUS_CONTROL))
                .bg(if routed {
                    alpha(accent, 0.16)
                } else {
                    p.bg_inset
                })
                .border_1()
                .border_color(if routed {
                    alpha(accent, 0.45)
                } else {
                    p.border_subtle
                })
                .cursor_pointer()
                .hover(|s| s.bg(p.bg_hover))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.toggle_channel_mix_route(id, col, cx);
                }))
                .child(icon(
                    glyph,
                    12.5,
                    if routed { accent } else { p.text_muted },
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(11.0))
                        .font_weight(if routed {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if routed { p.text_primary } else { p.text_muted })
                        .child(lbl.clone()),
                );

            let row = if routed {
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .child(route_btn)
                    .child(div().flex_1().min_w(px(84.0)).child(slider(
                        ElementId::Name(format!("pop-trim-fdr-{tag}").into()),
                        false,
                        gain_db_to_ratio(gain),
                        if muted { p.text_muted } else { accent },
                        p,
                        cx,
                        move |view, input, cx| view.channel_mix_slider_input(id, col, input, cx),
                    )))
                    .child(
                        div()
                            .id(ElementId::Name(format!("pop-trim-val-{tag}").into()))
                            .w(px(46.0))
                            .flex_none()
                            .text_right()
                            .text_size(px(11.0))
                            .font_family(MONO_FONT_FAMILY)
                            .font_features(tabular_nums())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if muted { p.text_muted } else { p.text_primary })
                            .cursor_pointer()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.set_channel_mix_gain(id, col, 0.0, cx);
                            }))
                            .child(readout),
                    )
                    .child(
                        icon_button(
                            ElementId::Name(format!("pop-trim-mute-{tag}").into()),
                            if muted { VOLUME_MUTED } else { VOLUME },
                            if muted { p.danger } else { p.text_secondary },
                            p,
                        )
                        .size(px(24.0))
                        .when(muted, |d| d.bg(alpha(p.danger, 0.16)))
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.toggle_channel_mix_mute(id, col, cx);
                        })),
                    )
            } else {
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .child(route_btn)
                    .child(
                        div()
                            .id(ElementId::Name(format!("pop-trim-add-{tag}").into()))
                            .flex_1()
                            .h(px(26.0))
                            .px(px(8.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(4.0))
                            .rounded(px(RADIUS_CONTROL))
                            .bg(p.bg_inset)
                            .border_1()
                            .border_color(p.border_subtle)
                            .text_size(px(10.5))
                            .text_color(p.text_muted)
                            .cursor_pointer()
                            .hover(|s| {
                                s.bg(p.bg_hover)
                                    .border_color(p.border_default)
                                    .text_color(p.text_primary)
                            })
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.set_channel_mix_routed(id, col, true, cx);
                            }))
                            .child(icon(PLUS, 11.0, p.text_muted))
                            .child(format!("Route to {lbl}")),
                    )
            };

            rows = rows.child(row);
        }

        let col = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(header)
            .child(divider(p))
            .child(rows)
            .child(
                div()
                    .pt(px(2.0))
                    .text_size(px(10.0))
                    .text_color(p.text_muted)
                    .child("Tip: Right-click any mix chip on a strip to mute it individually."),
            );

        let est_h = (104.0 + visible_mixes.len() as f32 * 36.0).clamp(150.0, 380.0);
        Some((326.0, est_h, col))
    }

    fn popover_support(&self, p: &Palette, cx: &mut Context<Self>) -> (f32, f32, Div) {
        let col = div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .px(px(8.0))
                    .pt(px(4.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(TEXT_CONTROL))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text_primary)
                            .child("Support Audiorist"),
                    )
                    .child(
                        div()
                            .px(px(7.0))
                            .py(px(2.0))
                            .rounded(px(RADIUS_PILL))
                            .bg(p.bg_inset)
                            .border_1()
                            .border_color(p.border_subtle)
                            .text_size(px(10.5))
                            .font_family(MONO_FONT_FAMILY)
                            .font_features(tabular_nums())
                            .text_color(p.text_muted)
                            .child(format!("v{}", env!("CARGO_PKG_VERSION"))),
                    ),
            )
            .child(
                div()
                    .px(px(8.0))
                    .pb(px(4.0))
                    .text_size(px(TEXT_CAPTION))
                    .text_color(p.text_muted)
                    .child(
                        "Free MIT open source. Support ongoing updates on GitHub Sponsors or Ko-fi.",
                    ),
            )
            .child(
                menu_item(
                    "pop-sup-sponsors",
                    Some(HEART),
                    "GitHub Sponsors",
                    false,
                    p.accent,
                    p,
                )
                .on_click(cx.listener(|view, _, _, cx| view.open_github_sponsors(cx))),
            )
            .child(
                menu_item(
                    "pop-sup-kofi",
                    Some(COFFEE),
                    "Support on Ko-fi",
                    false,
                    p.accent,
                    p,
                )
                .on_click(cx.listener(|view, _, _, cx| view.open_kofi(cx))),
            )
            .child(divider(p))
            .child(
                menu_item(
                    "pop-sup-settings",
                    Some(SLIDERS),
                    "About & Support in Settings",
                    false,
                    p.text_secondary,
                    p,
                )
                .on_click(cx.listener(|view, _, _, cx| view.open_support_settings(cx))),
            );

        (276.0, 210.0, col)
    }

    pub(crate) fn render_toasts(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if self.toasts.is_empty() {
            return None;
        }
        let p = self.palette();
        let banner_visible = !self.mini_mode
            && self.support_banner_visible
            && self.onboarding.is_none()
            && self.help.is_none()
            && self.fx_sheet.is_none()
            && self.apps_modal_channel.is_none();
        let bottom_offset = if self.mini_mode {
            84.0
        } else if banner_visible {
            210.0
        } else {
            86.0
        };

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

fn dsp_badge(p: &Palette) -> Div {
    div()
        .px(px(6.0))
        .h(px(18.0))
        .flex_none()
        .flex()
        .items_center()
        .rounded(px(RADIUS_PILL))
        .bg(alpha(p.accent, 0.16))
        .text_size(px(10.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.accent)
        .child("DSP")
}

fn conflict_pill(text: impl Into<SharedString>, warn: bool, p: &Palette) -> Div {
    div()
        .flex_none()
        .h(px(18.0))
        .max_w(px(136.0))
        .px(px(6.0))
        .flex()
        .items_center()
        .rounded(px(RADIUS_PILL))
        .bg(if warn {
            alpha(p.warn, 0.14)
        } else {
            p.bg_inset
        })
        .border_1()
        .border_color(if warn {
            alpha(p.warn, 0.35)
        } else {
            p.border_subtle
        })
        .text_size(px(10.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(if warn { p.warn } else { p.text_muted })
        .child(div().truncate().whitespace_nowrap().child(text.into()))
}

fn app_picker_row(
    id: ElementId,
    app: &AudioAppInfo,
    window_title: Option<String>,
    checked: bool,
    in_use_by: Option<&str>,
    p: &Palette,
) -> gpui::Stateful<Div> {
    let meta = window_title
        .filter(|t| !t.eq_ignore_ascii_case(&app.display_name))
        .unwrap_or_else(|| app.process_name.clone());
    let conflicted = in_use_by.is_some() && !checked;

    div()
        .id(id)
        .w_full()
        .px(px(8.0))
        .py(px(6.0))
        .flex()
        .items_center()
        .gap(px(9.0))
        .rounded(px(RADIUS_CONTROL - 1.0))
        .when(conflicted, |d| d.opacity(0.55))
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
        .when(conflicted, |d| {
            d.when_some(in_use_by, |el, ch_name| {
                el.child(conflict_pill(format!("In use · {ch_name}"), false, p))
            })
        })
        .when(checked, |d| d.child(icon(CHECK, 14.0, p.accent)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, size};

    #[test]
    fn can_remove_mix_requires_more_than_one_visible_mix() {
        use crate::domain::models::CustomMixState;
        use uuid::Uuid;

        let mut state = MixerState::empty();
        // Default MixerState::empty() has Monitor + Stream visible (count = 2).
        assert_eq!(state.visible_mix_count(), 2);
        assert!(can_remove_mix(&state));

        // Hiding Stream leaves only Monitor (count = 1): cannot remove last mix.
        state.master.hide_stream_mix = true;
        assert_eq!(state.visible_mix_count(), 1);
        assert!(!can_remove_mix(&state));

        // Adding a custom mix brings visible count to 2: both mixes can be removed.
        let id = Uuid::new_v4();
        state.custom_mixes.push(CustomMixState {
            id,
            name: "IEM".into(),
            kind: MixKind::Hardware,
            output_device_id: None,
            gain_db: 0.0,
            muted: false,
            color_accent: "#38BDF8".into(),
        });
        assert_eq!(state.visible_mix_count(), 2);
        assert!(can_remove_mix(&state));

        // Hiding Monitor too leaves only the 1 custom mix: cannot remove the sole mix.
        state.master.hide_monitor_mix = true;
        assert_eq!(state.visible_mix_count(), 1);
        assert!(!can_remove_mix(&state));
        assert_eq!(
            MatrixMixTarget::Custom(id).to_column_id(),
            MixColumnId::Custom { id }
        );
    }

    #[test]
    fn popover_placement_clamps_and_flips_upward_on_maximized_bottom_click() {
        let vp = size(px(1280.0), px(780.0));
        assert_eq!(
            clamp_popover_placement(point(px(200.0), px(100.0)), vp, 240.0, 200.0),
            PopoverPlacement {
                x: 200.0,
                anchor: VerticalAnchor::Top(100.0),
            }
        );
        // Negative/tiny coordinates clamp safely to the 16px margin.
        assert_eq!(
            clamp_popover_placement(point(px(-20.0), px(0.0)), vp, 240.0, 200.0),
            PopoverPlacement {
                x: 16.0,
                anchor: VerticalAnchor::Top(16.0),
            }
        );

        // Maximized 1920x1096 bottom-left click (Profiles / bottom Master Dock) flips UPWARD.
        let max_vp = size(px(1920.0), px(1096.0));
        assert_eq!(
            clamp_popover_placement(point(px(32.0), px(1040.0)), max_vp, 252.0, 360.0),
            PopoverPlacement {
                x: 32.0,
                anchor: VerticalAnchor::Bottom(62.0),
            }
        );
        // Extreme bottom-right corner respects 16px safety margins on both axes.
        assert_eq!(
            clamp_popover_placement(point(px(1910.0), px(1092.0)), max_vp, 360.0, 440.0),
            PopoverPlacement {
                x: 1544.0,
                anchor: VerticalAnchor::Bottom(16.0),
            }
        );
    }

    #[test]
    fn channel_effects_popover_filters_builtin_and_plugins() {
        use crate::domain::models::PluginFormat;

        let catalog = vec![
            PluginDescriptor {
                id: "1".into(),
                name: "Elgato Wave EQ".into(),
                vendor: "Elgato".into(),
                format: PluginFormat::Vst3,
                path: "elgato.vst3".into(),
            },
            PluginDescriptor {
                id: "2".into(),
                name: "ReaGate".into(),
                vendor: "Cockos".into(),
                format: PluginFormat::Vst2,
                path: "reagate.dll".into(),
            },
            PluginDescriptor {
                id: "3".into(),
                name: "MuseFX Limiter".into(),
                vendor: "MuseFX".into(),
                format: PluginFormat::Clap,
                path: "muse.clap".into(),
            },
        ];

        assert_eq!(
            filter_builtin_effects("", EffectsPopoverFilter::All).len(),
            9
        );
        assert_eq!(
            filter_builtin_effects("feedback", EffectsPopoverFilter::BuiltIn),
            vec![BuiltinEffectKind::AntiFeedback]
        );
        assert_eq!(
            filter_builtin_effects("noise", EffectsPopoverFilter::BuiltIn),
            vec![BuiltinEffectKind::RnNoise, BuiltinEffectKind::NoiseGate]
        );
        assert!(filter_builtin_effects("", EffectsPopoverFilter::Vst3).is_empty());

        assert!(filter_popover_plugins(&catalog, "", EffectsPopoverFilter::BuiltIn).is_empty());
        assert_eq!(
            filter_popover_plugins(&catalog, "", EffectsPopoverFilter::All).len(),
            3
        );
        assert_eq!(
            filter_popover_plugins(&catalog, "elgato", EffectsPopoverFilter::Vst3)[0].name,
            "Elgato Wave EQ"
        );
        assert_eq!(
            filter_popover_plugins(&catalog, "", EffectsPopoverFilter::Vst2)[0].name,
            "ReaGate"
        );
        assert_eq!(
            filter_popover_plugins(&catalog, "muse", EffectsPopoverFilter::Clap)[0].name,
            "MuseFX Limiter"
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

    #[test]
    fn source_conflict_helpers_catch_duplicate_apps_inputs_and_loopback_buses() {
        use crate::domain::models::{ChannelConfig, ChannelKind, CustomMixState};
        use uuid::Uuid;

        let mut state = MixerState::empty();
        let hp = AudioDeviceInfo {
            id: "hp-1".into(),
            name: "Headphones".into(),
            direction: AudioDirection::Output,
            is_default: true,
            is_elgato_virtual: false,
            sample_rate: 48_000,
            channels: 2,
        };
        let cable = AudioDeviceInfo {
            id: "cable-1".into(),
            name: "CABLE Input (VB-Audio Virtual Cable)".into(),
            direction: AudioDirection::Output,
            is_default: false,
            is_elgato_virtual: false,
            sample_rate: 48_000,
            channels: 2,
        };
        let vaio = AudioDeviceInfo {
            id: "vaio-1".into(),
            name: "VoiceMeeter Input".into(),
            direction: AudioDirection::Output,
            is_default: false,
            is_elgato_virtual: false,
            sample_rate: 48_000,
            channels: 2,
        };
        let obs_mix = AudioDeviceInfo {
            id: "obs-sink".into(),
            name: "OBS Virtual Sink".into(),
            direction: AudioDirection::Output,
            is_default: false,
            is_elgato_virtual: false,
            sample_rate: 48_000,
            channels: 2,
        };
        let mic_def = AudioDeviceInfo {
            id: "mic-1".into(),
            name: "USB Mic".into(),
            direction: AudioDirection::Input,
            is_default: true,
            is_elgato_virtual: false,
            sample_rate: 48_000,
            channels: 1,
        };
        let mic_line = AudioDeviceInfo {
            id: "line-2".into(),
            name: "Focusrite Line".into(),
            direction: AudioDirection::Input,
            is_default: false,
            is_elgato_virtual: false,
            sample_rate: 48_000,
            channels: 2,
        };

        state.master.stream.output_device_id = Some("cable-1".into());
        state.custom_mixes.push(CustomMixState {
            id: Uuid::new_v4(),
            name: "OBS Bus".into(),
            kind: MixKind::Virtual,
            output_device_id: Some("obs-sink".into()),
            gain_db: 0.0,
            muted: false,
            color_accent: "#10B981".into(),
        });

        let ch_app = ChannelState::from_config(
            ChannelConfig {
                name: "Music".into(),
                kind: ChannelKind::Music,
                input_device_id: None,
                color_accent: None,
                source: Some(AudioSource::Application {
                    process_name: "Spotify.exe".into(),
                    pid: Some(42),
                    isolated_device_id: None,
                    isolated_device_name: None,
                }),
            },
            0,
        );
        let ch_mic = ChannelState::from_config(
            ChannelConfig {
                name: "Mic".into(),
                kind: ChannelKind::Mic,
                input_device_id: None,
                color_accent: None,
                source: Some(AudioSource::DefaultInput),
            },
            1,
        );
        let ch_line = ChannelState::from_config(
            ChannelConfig {
                name: "Line".into(),
                kind: ChannelKind::Aux,
                input_device_id: None,
                color_accent: None,
                source: Some(AudioSource::InputDevice {
                    device_id: "line-2".into(),
                }),
            },
            2,
        );
        let ch_vaio = ChannelState::from_config(
            ChannelConfig {
                name: "Game VAIO".into(),
                kind: ChannelKind::Game,
                input_device_id: None,
                color_accent: None,
                source: Some(AudioSource::LoopbackDevice {
                    device_id: "vaio-1".into(),
                }),
            },
            3,
        );
        let ch_sys = ChannelState::from_config(
            ChannelConfig {
                name: "System".into(),
                kind: ChannelKind::System,
                input_device_id: None,
                color_accent: None,
                source: Some(AudioSource::DefaultSystemLoopback),
            },
            4,
        );

        let app_id = ch_app.id;
        let vaio_id = ch_vaio.id;
        let sys_id = ch_sys.id;
        state.channels = vec![ch_app, ch_mic, ch_line, ch_vaio, ch_sys];
        let devices = vec![
            hp.clone(),
            cable.clone(),
            vaio.clone(),
            obs_mix.clone(),
            mic_def.clone(),
            mic_line.clone(),
        ];

        assert_eq!(
            app_in_use_by(&state.channels, "spotify", None).as_deref(),
            Some("Music")
        );
        assert_eq!(
            app_in_use_by(&state.channels, "Spotify.exe", Some(app_id)),
            None
        );

        assert_eq!(
            input_device_in_use_by(&state.channels, &mic_def, None).as_deref(),
            Some("Mic")
        );
        assert_eq!(
            input_device_in_use_by(&state.channels, &mic_line, None).as_deref(),
            Some("Line")
        );

        assert_eq!(
            system_loopback_in_use_by(&state.channels, None).as_deref(),
            Some("System")
        );
        assert_eq!(
            system_loopback_in_use_by(&state.channels, Some(sys_id)),
            None
        );

        // Implicit default A1 output triggers ActiveOutput("My Mix").
        assert_eq!(
            loopback_conflict(&state, &devices, &hp, None),
            Some(LoopbackConflict::ActiveOutput("My Mix".into()))
        );
        // Explicit A1 overrides implicit default; System channel still flags default device InUseBy.
        state.master.monitor.output_device_id = Some("other-dac".into());
        assert_eq!(
            loopback_conflict(&state, &devices, &hp, None),
            Some(LoopbackConflict::InUseBy("System".into()))
        );
        assert_eq!(loopback_conflict(&state, &devices, &hp, Some(sys_id)), None);

        assert_eq!(
            loopback_conflict(&state, &devices, &cable, None),
            Some(LoopbackConflict::ActiveOutput("Stream Mix".into()))
        );
        assert_eq!(
            loopback_conflict(&state, &devices, &obs_mix, None),
            Some(LoopbackConflict::ActiveOutput("OBS Bus".into()))
        );
        assert_eq!(
            loopback_conflict(&state, &devices, &vaio, None),
            Some(LoopbackConflict::InUseBy("Game VAIO".into()))
        );
        assert_eq!(
            loopback_conflict(&state, &devices, &vaio, Some(vaio_id)),
            None
        );
    }
}
