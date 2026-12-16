//! Mixer page: two distinct studio looks — Wave Link (Matrix routing grid) and Console
//! (tactile Voicemeeter-inspired strips with a Vertical/Horizontal orientation toggle,
//! right-side Master Bus Rack in Vertical, and slim bottom Master Bar in Horizontal).

use std::rc::Rc;

use gpui::{
    div, prelude::*, px, Context, Div, ElementId, FontWeight, IntoElement, MouseButton,
    ScrollEvent, Window,
};

use crate::domain::models::{AudioSource, ChannelKind, ChannelState};
use crate::system::settings::{MixerLayout, PotatoAppsDisplay};
use crate::ui::components::controls::{
    button, button_raw, icon_button, segmented_compact, toggle_pill, ViewAction,
};
use crate::ui::design::icons::{
    icon, ALERT_TRIANGLE, CHEVRON_LEFT, CHEVRON_RIGHT, EYE, LAYOUT_MATRIX, MIXER, PLUS, ROUTING,
    SPECTRUM_BARS, WIN_CLOSE,
};
use crate::ui::design::theme::{alpha, Palette};
use crate::ui::design::tokens::{CARD_WIDTH_PRO_PX, CARD_WIDTH_SIMPLE_PX, RADIUS_CONTROL};
use crate::ui::design::typography::{
    MONO_FONT_FAMILY, TEXT_CAPTION, TEXT_CONTROL, TEXT_PAGE_TITLE,
};
use crate::ui::layout::studio_dock::{
    should_show_potato_studio_dock, POTATO_STUDIO_DOCK_MIN_VIEWPORT_H,
};
use crate::ui::overlays::popovers::PopoverKind;
use crate::ui::pages::effects::is_hardware_input_channel;
use crate::ui::state::{shift_scroll_x, MixerView};

const DECK_GAP_PX: f32 = 8.0;
const DECK_PAD_X_PX: f32 = 32.0;
const POTATO_DECK_GAP_PX: f32 = 6.0;
const POTATO_DECK_PAD_X_PX: f32 = 24.0;
const POTATO_CARD_MIN_PX: f32 = 108.0;
const POTATO_CARD_MAX_PX: f32 = 268.0;
const POTATO_MAX_CONSOLE_W_PX: f32 = 1920.0;
const POTATO_RACK_GAP_PX: f32 = 12.0;
const RACK_GAP_PX: f32 = 10.0;
const VERTICAL_STRIP_MAX_PX: f32 = 268.0;
pub(crate) const VM_SECTION_DIVIDER_PX: f32 = 13.0;
const RACK_STRIP_W_PX: f32 = 102.0;
const RACK_STRIP_GAP_PX: f32 = 6.0;
const RACK_PAD_X_PX: f32 = 16.0;
const RACK_MIN_W_PX: f32 = 248.0;
const RACK_MAX_W_PX: f32 = 420.0;

/// Balanced maximum desk height for the 1-screen Potato console so fader travel stays
/// studio-proportioned (~260–300px) on 1080p/1440p maximized monitors instead of stretching 600px+.
pub(crate) const fn potato_console_max_height(apps_display: PotatoAppsDisplay) -> f32 {
    match apps_display {
        PotatoAppsDisplay::InlineBay => 708.0,
        PotatoAppsDisplay::CompactPill => 630.0,
    }
}

pub(crate) fn is_potato_hardware_strip(ch: &ChannelState) -> bool {
    is_hardware_input_channel(ch)
        || (ch.kind == ChannelKind::Aux && matches!(ch.source, AudioSource::None))
}

pub(crate) fn partition_voicemeeter_strips<'a>(
    visible: &[&'a ChannelState],
) -> (Vec<&'a ChannelState>, Vec<&'a ChannelState>) {
    let mut hw = Vec::new();
    let mut virt = Vec::new();
    for &ch in visible {
        if is_potato_hardware_strip(ch) {
            hw.push(ch);
        } else {
            virt.push(ch);
        }
    }
    (hw, virt)
}

/// Computes right-side Potato Master Section width so all 8 slim master bus faders
/// (`A1-A5 | B1-B3`) and the top `A1-A5` Hardware Out grid scale cleanly from 1280px to 1920px+
/// with zero horizontal scrolling and zero dead void.
pub(crate) fn potato_master_rack_width(viewport_width_px: f32, sidebar_width_px: f32) -> f32 {
    if !viewport_width_px.is_finite() || !sidebar_width_px.is_finite() {
        return 396.0;
    }
    let avail = (viewport_width_px - sidebar_width_px - POTATO_DECK_PAD_X_PX)
        .clamp(372.0, POTATO_MAX_CONSOLE_W_PX);
    (avail * 0.32).clamp(372.0, 580.0).floor()
}

/// Computes Potato strip width (`108..268px`) so all 6 Potato strips (`3 HW + 3 Virtual`)
/// fit cleanly side-by-side at `1280px` and fill maximized `1920px` screens with zero dead gap.
pub(crate) fn potato_card_width(
    viewport_width_px: f32,
    sidebar_width_px: f32,
    reserved_right_px: f32,
    visible_count: usize,
    divider_extra_px: f32,
) -> f32 {
    if !viewport_width_px.is_finite()
        || !sidebar_width_px.is_finite()
        || !reserved_right_px.is_finite()
        || !divider_extra_px.is_finite()
    {
        return POTATO_CARD_MIN_PX;
    }
    let count = visible_count.max(1);
    let console_w = (viewport_width_px - sidebar_width_px - POTATO_DECK_PAD_X_PX)
        .clamp(0.0, POTATO_MAX_CONSOLE_W_PX);
    let avail_w = (console_w - reserved_right_px - divider_extra_px.max(0.0)).max(0.0);
    let gaps = count.saturating_sub(1) as f32 * POTATO_DECK_GAP_PX;
    (((avail_w - gaps) / count as f32).floor()).clamp(POTATO_CARD_MIN_PX, POTATO_CARD_MAX_PX)
}

/// Tightly couples console desk width to visible strips + Master Section so wide monitors
/// never open a dead horizontal void between the strips and the Master buses.
pub(crate) fn coupled_console_desk_width(
    strips_total_px: f32,
    rack_w_px: f32,
    gap_px: f32,
    avail_px: f32,
) -> f32 {
    if !strips_total_px.is_finite()
        || !rack_w_px.is_finite()
        || !gap_px.is_finite()
        || !avail_px.is_finite()
    {
        return POTATO_MAX_CONSOLE_W_PX;
    }
    (strips_total_px.max(0.0) + gap_px.max(0.0) + rack_w_px.max(0.0))
        .ceil()
        .min(avail_px.max(0.0))
        .min(POTATO_MAX_CONSOLE_W_PX)
}

/// Computes the right-side Master Bus Rack width in Vertical Console mode so 2–3 mixes fit
/// without horizontal scrolling while 4+ mixes scroll cleanly inside a bounded rack.
pub(crate) fn vertical_master_rack_width(
    viewport_width_px: f32,
    sidebar_width_px: f32,
    visible_mix_count: usize,
) -> f32 {
    let mixes = visible_mix_count.max(1);
    let ideal = mixes as f32 * RACK_STRIP_W_PX
        + mixes.saturating_sub(1) as f32 * RACK_STRIP_GAP_PX
        + RACK_PAD_X_PX;
    let avail = if viewport_width_px.is_finite() && sidebar_width_px.is_finite() {
        (viewport_width_px - sidebar_width_px - DECK_PAD_X_PX).max(RACK_MIN_W_PX)
    } else {
        1180.0
    };
    let cap = (avail * 0.36).clamp(RACK_MIN_W_PX, RACK_MAX_W_PX);
    ideal.clamp(RACK_MIN_W_PX, cap).floor()
}

/// Responsive width for Vertical Console channel strips: stretches cleanly across available
/// workspace (after reserving the right Master Rack) up to `216px` and floors at `base_w`
/// so narrow windows scroll smoothly.
pub(crate) fn vertical_card_width(
    viewport_width_px: f32,
    sidebar_width_px: f32,
    reserved_right_px: f32,
    visible_count: usize,
    base_w: f32,
    divider_extra_px: f32,
) -> f32 {
    if !viewport_width_px.is_finite()
        || !sidebar_width_px.is_finite()
        || !reserved_right_px.is_finite()
        || !divider_extra_px.is_finite()
    {
        return base_w;
    }
    let count = visible_count.max(1);
    let avail_w = (viewport_width_px
        - sidebar_width_px
        - DECK_PAD_X_PX
        - reserved_right_px
        - divider_extra_px.max(0.0))
    .max(0.0);
    let gaps = count.saturating_sub(1) as f32 * DECK_GAP_PX;
    (((avail_w - gaps) / count as f32).floor())
        .max(base_w)
        .min(VERTICAL_STRIP_MAX_PX)
}

impl MixerView {
    pub(crate) fn render_empty_deck(&self, cx: &mut Context<Self>) -> Div {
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
                    .text_size(px(TEXT_PAGE_TITLE))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("No channels shown"),
            )
            .child(
                div()
                    .text_size(px(TEXT_CONTROL))
                    .text_color(p.text_secondary)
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
                        button_raw("empty-add", Some(PLUS), "Add Channel", &p),
                        PopoverKind::Add,
                        cx,
                    )),
            )
    }

    /// Clean two-tab workspace switcher (`Wave Link | Potato`).
    pub(crate) fn render_layout_switcher(
        &self,
        layout: MixerLayout,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.palette();
        let is_potato = layout != MixerLayout::Matrix || self.state.master.voicemeeter_mode;
        let is_wavelink = !is_potato;

        let make_tab =
            |id: String, glyph: gpui::assets::IconName, label: &'static str, active: bool| {
                div()
                    .id(ElementId::Name(id.into()))
                    .h(px(28.0))
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .rounded(px(RADIUS_CONTROL))
                    .text_size(px(TEXT_CAPTION))
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(if active {
                        p.text_primary
                    } else {
                        p.text_secondary
                    })
                    .when(active, |d| d.bg(p.bg_elevated))
                    .when(!active, |d| d.hover(|s| s.text_color(p.text_primary)))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(icon(
                        glyph,
                        14.0,
                        if active { p.text_accent } else { p.text_muted },
                    ))
                    .child(label)
            };

        div()
            .flex()
            .items_center()
            .p(px(3.0))
            .gap(px(2.0))
            .rounded(px(RADIUS_CONTROL + 2.0))
            .bg(p.bg_surface)
            .border_1()
            .border_color(p.border_subtle)
            .child(
                make_tab(
                    "mix-look-wavelink".into(),
                    LAYOUT_MATRIX,
                    "Wave Link",
                    is_wavelink,
                )
                .on_click(cx.listener(|view, _, _, cx| {
                    view.switch_to_wavelink_workspace(cx);
                })),
            )
            .child(
                make_tab("mix-look-potato".into(), MIXER, "Potato", is_potato).on_click(
                    cx.listener(|view, _, _, cx| {
                        view.switch_to_voicemeeter_workspace(cx);
                    }),
                ),
            )
    }

    /// Calm matte diagnostic banner shared by Console and Wave Link Matrix when a real
    /// loopback conflict, system-overlap risk, or single-interface guardrail is active.
    pub(crate) fn render_mixer_diagnostic_banner(
        &self,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if self.diagnostic_banner_dismissed {
            return None;
        }
        let diag = self.routing_diagnostics();
        let (is_warn, message, action_btn) = if !diag.output_loopback_conflicts.is_empty()
            || !diag.duplicate_loopback_channels.is_empty()
        {
            let msg = if !diag.output_loopback_conflicts.is_empty() {
                "Routing conflict: a channel captures an active output bus, causing repeated audio."
            } else {
                "Duplicate loopback: multiple channels capture the same playback device."
            };
            let btn = button("diag-fix-overlap", Some(ROUTING), "Fix Overlap", p)
                .h(px(24.0))
                .px(px(9.0))
                .text_size(px(TEXT_CAPTION))
                .on_click(cx.listener(|view, _, _, cx| view.fix_routing_overlap(cx)))
                .into_any_element();
            (true, msg, Some(btn))
        } else if diag.system_overlap_warning {
            let btn = match (
                diag.recommended_system_sink_id,
                diag.recommended_system_sink_name,
            ) {
                (Some(sink_id), Some(sink_name)) => {
                    let lbl = format!("Isolate System -> {sink_name}");
                    button("diag-isolate-sys", Some(ROUTING), lbl, p)
                        .h(px(24.0))
                        .px(px(9.0))
                        .text_size(px(TEXT_CAPTION))
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.isolate_system_audio(sink_id.clone(), sink_name.clone(), cx);
                        }))
                        .into_any_element()
                }
                _ => button("diag-fix-overlap", Some(ROUTING), "Fix Overlap", p)
                    .h(px(24.0))
                    .px(px(9.0))
                    .text_size(px(TEXT_CAPTION))
                    .on_click(cx.listener(|view, _, _, cx| view.fix_routing_overlap(cx)))
                    .into_any_element(),
            };
            (
                true,
                "System Audio overlaps with app channels on the same bus (double audio).",
                Some(btn),
            )
        } else if diag.single_interface_mode && !diag.unisolated_app_channels.is_empty() {
            (
                false,
                "Single-interface mode: un-isolated apps stay off A1 (zero speaker doubling) while mixing to Stream/B1. Install VB-Cable or AudTato VAD for independent headphone faders.",
                None,
            )
        } else {
            return None;
        };

        let icon_glyph = if is_warn { ALERT_TRIANGLE } else { ROUTING };
        let icon_tint = if is_warn { p.warn } else { p.text_secondary };
        let border_col = if is_warn {
            alpha(p.warn, 0.35)
        } else {
            p.border_subtle
        };

        Some(
            div()
                .w_full()
                .min_h(px(34.0))
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(RADIUS_CONTROL + 2.0))
                .bg(p.bg_surface)
                .border_1()
                .border_color(border_col)
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(icon(icon_glyph, 14.0, icon_tint))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(TEXT_CAPTION))
                        .text_color(p.text_secondary)
                        .child(message),
                )
                .children(action_btn)
                .child(
                    icon_button("diag-banner-dismiss", WIN_CLOSE, p.text_muted, p)
                        .size(px(22.0))
                        .on_click(cx.listener(|view, _, _, cx| view.dismiss_diagnostic_banner(cx))),
                ),
        )
    }

    pub(crate) fn render_mixer_page(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let layout = self.settings.effective_mixer_layout();
        if layout == MixerLayout::Matrix {
            return self.render_matrix_page(window, cx);
        }
        let p = self.palette();
        let horizontal = layout == MixerLayout::Horizontal;
        let visible: Vec<&ChannelState> =
            self.state.channels.iter().filter(|c| !c.hidden).collect();
        let visible_mixes = self.state.ordered_visible_mix_columns();
        let vm_console = self.state.master.voicemeeter_mode;
        let potato_one_screen = !horizontal && vm_console;
        let (hw_strips, virt_strips) = partition_voicemeeter_strips(&visible);
        let show_vm_sections =
            potato_one_screen && !hw_strips.is_empty() && !virt_strips.is_empty();
        let divider_extra_px = if show_vm_sections {
            VM_SECTION_DIVIDER_PX
        } else {
            0.0
        };

        let deck_pad_x = if potato_one_screen {
            POTATO_DECK_PAD_X_PX
        } else {
            DECK_PAD_X_PX
        };
        let deck_gap = if potato_one_screen {
            POTATO_DECK_GAP_PX
        } else {
            DECK_GAP_PX
        };

        let viewport_w = f32::from(window.viewport_size().width);
        let viewport_h = f32::from(window.viewport_size().height);
        let sidebar_w = self.sidebar_width(window);
        let can_show_studio_dock = potato_one_screen
            && viewport_h.is_finite()
            && viewport_h >= POTATO_STUDIO_DOCK_MIN_VIEWPORT_H;
        let show_studio_dock = should_show_potato_studio_dock(
            potato_one_screen,
            self.settings.potato_studio_dock,
            viewport_h,
        );
        let rack_gap = if potato_one_screen {
            POTATO_RACK_GAP_PX
        } else {
            RACK_GAP_PX
        };
        let rack_w = if potato_one_screen {
            potato_master_rack_width(viewport_w, sidebar_w)
        } else {
            vertical_master_rack_width(viewport_w, sidebar_w, visible_mixes.len())
        };
        let reserved_right = rack_w + rack_gap;
        let base_card_w = if self.is_pro() {
            CARD_WIDTH_PRO_PX
        } else {
            CARD_WIDTH_SIMPLE_PX
        };
        let card_w = if potato_one_screen {
            potato_card_width(
                viewport_w,
                sidebar_w,
                reserved_right,
                visible.len(),
                divider_extra_px,
            )
        } else {
            vertical_card_width(
                viewport_w,
                sidebar_w,
                reserved_right,
                visible.len(),
                base_card_w,
                divider_extra_px,
            )
        };
        let console_w = (viewport_w - sidebar_w - deck_pad_x).clamp(0.0, POTATO_MAX_CONSOLE_W_PX);
        let avail_strips_w = (console_w - reserved_right).max(0.0);
        let total_cards_w = visible.len() as f32 * card_w
            + visible.len().saturating_sub(1) as f32 * deck_gap
            + divider_extra_px;

        let layout_toggle = self.render_layout_switcher(layout, cx);
        let apps_display = self.settings.potato_apps_display;
        let apps_mode_toggle = potato_one_screen.then(|| {
            let inline_act: ViewAction =
                Rc::new(|v, cx| v.set_potato_apps_display(PotatoAppsDisplay::InlineBay, cx));
            let pill_act: ViewAction =
                Rc::new(|v, cx| v.set_potato_apps_display(PotatoAppsDisplay::CompactPill, cx));
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(px(TEXT_CAPTION))
                        .text_color(p.text_muted)
                        .child("Apps"),
                )
                .child(segmented_compact(
                    "potato-apps-mode",
                    vec![
                        (
                            "Inline".into(),
                            apps_display == PotatoAppsDisplay::InlineBay,
                            inline_act,
                        ),
                        (
                            "Compact".into(),
                            apps_display == PotatoAppsDisplay::CompactPill,
                            pill_act,
                        ),
                    ],
                    &p,
                    cx,
                ))
        });

        let show_deck_scroll_btns = !horizontal && total_cards_w > avail_strips_w + 1.0;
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
                        if at_start {
                            p.text_muted
                        } else {
                            p.text_secondary
                        },
                        &p,
                    )
                    .size(px(28.0))
                    .bg(p.bg_surface)
                    .border_1()
                    .border_color(p.border_subtle)
                    .when(at_start, |d| d.opacity(0.5))
                    .on_click(cx.listener(|view, _, _, cx| {
                        shift_scroll_x(&view.channel_deck_scroll, 220.0);
                        cx.notify();
                    })),
                )
                .child(
                    icon_button(
                        "deck-scroll-right",
                        CHEVRON_RIGHT,
                        if at_end {
                            p.text_muted
                        } else {
                            p.text_secondary
                        },
                        &p,
                    )
                    .size(px(28.0))
                    .bg(p.bg_surface)
                    .border_1()
                    .border_color(p.border_subtle)
                    .when(at_end, |d| d.opacity(0.5))
                    .on_click(cx.listener(|view, _, _, cx| {
                        shift_scroll_x(&view.channel_deck_scroll, -220.0);
                        cx.notify();
                    })),
                )
        });

        let dock_toggle = can_show_studio_dock.then(|| {
            let open = self.settings.potato_studio_dock;
            div()
                .id("potato-dock-toggle")
                .h(px(28.0))
                .px(px(9.0))
                .rounded(px(RADIUS_CONTROL))
                .bg(if open { p.bg_elevated } else { p.bg_surface })
                .border_1()
                .border_color(p.border_subtle)
                .flex()
                .items_center()
                .gap(px(5.0))
                .text_size(px(TEXT_CAPTION))
                .font_weight(if open {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(if open {
                    p.text_primary
                } else {
                    p.text_secondary
                })
                .cursor_pointer()
                .hover(|s| s.bg(p.bg_hover).text_color(p.text_primary))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|view, _, _, cx| view.toggle_potato_studio_dock(cx)))
                .child(icon(
                    SPECTRUM_BARS,
                    12.5,
                    if open { p.text_accent } else { p.text_muted },
                ))
                .child("Dock")
        });

        let discord_safe = self.state.master.discord_stream_safe;
        let discord_safe_toggle = toggle_pill(
            "mix-discord-safe",
            if discord_safe {
                "Discord Safe: ON"
            } else {
                "Discord Safe"
            },
            discord_safe,
            p.success,
            &p,
        )
        .h(px(28.0))
        .px(px(10.0))
        .text_size(px(TEXT_CAPTION))
        .on_click(cx.listener(|view, _, _, cx| view.toggle_discord_stream_safe(cx)));

        let header_controls = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(discord_safe_toggle)
            .children(apps_mode_toggle)
            .children(dock_toggle)
            .children(scroll_btns)
            .child(layout_toggle);

        let mixer_header = div()
            .flex_none()
            .w_full()
            .px(px(16.0))
            .pt(px(14.0))
            .pb(px(6.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .text_size(px(TEXT_PAGE_TITLE))
                            .font_weight(FontWeight::BOLD)
                            .text_color(p.text_primary)
                            .child("Mixer"),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_CAPTION))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text_muted)
                            .child(format!(
                                "{} inputs · {} mixes",
                                visible.len(),
                                visible_mixes.len()
                            )),
                    ),
            )
            .child(header_controls);

        let diag_banner = self
            .render_mixer_diagnostic_banner(&p, cx)
            .map(|b| div().flex_none().w_full().px(px(16.0)).pt(px(4.0)).child(b));

        if horizontal {
            let deck = if visible.is_empty() {
                self.render_empty_deck(cx).into_any_element()
            } else {
                let mut list = div()
                    .w_full()
                    .max_w(px(1240.0))
                    .mx_auto()
                    .flex()
                    .flex_col()
                    .gap(px(6.0));
                for ch in &visible {
                    list = list.child(self.render_horizontal_channel_card(ch, &visible_mixes, cx));
                }
                div()
                    .id("channel-deck-h")
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .overflow_y_scroll()
                    .px(px(deck_pad_x * 0.5))
                    .py(px(10.0))
                    .child(list)
                    .into_any_element()
            };

            return div()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .flex()
                .flex_col()
                .child(mixer_header)
                .children(diag_banner)
                .child(deck)
                .child(self.render_dock(cx));
        }

        // Vertical Console: Input Strips (left) + Dedicated Master Bus Rack (right), full height.
        let inputs_area = if visible.is_empty() {
            self.render_empty_deck(cx).into_any_element()
        } else {
            let mut inner = div()
                .flex_none()
                .h_full()
                .min_h(px(0.0))
                .flex()
                .flex_row()
                .items_stretch()
                .justify_start()
                .gap(px(deck_gap));
            if show_vm_sections {
                let section_caption = |label: &'static str| {
                    div()
                        .flex_none()
                        .h(px(16.0))
                        .pl(px(2.0))
                        .flex()
                        .items_center()
                        .text_size(px(10.0))
                        .font_family(MONO_FONT_FAMILY)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_muted)
                        .child(label)
                };
                let mut hw_row = div()
                    .flex_1()
                    .min_h(px(0.0))
                    .flex()
                    .flex_row()
                    .items_stretch()
                    .gap(px(deck_gap));
                for ch in &hw_strips {
                    hw_row = hw_row.child(self.render_potato_channel_strip(
                        ch,
                        &visible_mixes,
                        card_w,
                        true,
                        cx,
                    ));
                }
                let mut virt_row = div()
                    .flex_1()
                    .min_h(px(0.0))
                    .flex()
                    .flex_row()
                    .items_stretch()
                    .gap(px(deck_gap));
                for ch in &virt_strips {
                    virt_row = virt_row.child(self.render_potato_channel_strip(
                        ch,
                        &visible_mixes,
                        card_w,
                        false,
                        cx,
                    ));
                }
                inner = inner
                    .child(
                        div()
                            .flex_none()
                            .h_full()
                            .min_h(px(0.0))
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(section_caption("HARDWARE INPUTS"))
                            .child(hw_row),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px(1.0))
                            .h_full()
                            .pt(px(22.0))
                            .pb(px(4.0))
                            .mx(px(3.0))
                            .child(div().w_full().h_full().bg(p.border_subtle)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .h_full()
                            .min_h(px(0.0))
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(section_caption("VIRTUAL INPUTS"))
                            .child(virt_row),
                    );
            } else {
                for ch in &visible {
                    if potato_one_screen {
                        let is_hw = is_potato_hardware_strip(ch);
                        inner = inner.child(self.render_potato_channel_strip(
                            ch,
                            &visible_mixes,
                            card_w,
                            is_hw,
                            cx,
                        ));
                    } else {
                        inner =
                            inner.child(self.render_channel_card(ch, card_w, &visible_mixes, cx));
                    }
                }
            }
            let deck_scroll = self.channel_deck_scroll.clone();
            div()
                .id("channel-deck")
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .min_h(px(0.0))
                .flex()
                .flex_row()
                .items_stretch()
                .overflow_x_scroll()
                .track_scroll(&self.channel_deck_scroll)
                .on_scroll(cx.listener(move |_, _ev: &ScrollEvent, _, cx| {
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

        let desk_w = if visible.is_empty() {
            console_w
        } else {
            coupled_console_desk_width(total_cards_w, rack_w, rack_gap, console_w)
        };
        let master_rack =
            self.render_vertical_master_rack(&visible_mixes, rack_w, !show_studio_dock, cx);
        let console_desk = div()
            .flex_1()
            .w_full()
            .max_w(px(desk_w))
            .mx_auto()
            .when(potato_one_screen, |d| {
                d.max_h(px(potato_console_max_height(apps_display)))
            })
            .min_h(px(0.0))
            .flex()
            .flex_row()
            .items_stretch()
            .gap(px(rack_gap))
            .child(inputs_area)
            .child(master_rack);

        let studio_dock = show_studio_dock.then(|| self.render_potato_studio_dock(desk_w, cx));

        div()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .flex()
            .flex_col()
            .child(mixer_header)
            .children(diag_banner)
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .px(px(deck_pad_x * 0.5))
                    .pt(px(12.0))
                    .pb(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(console_desk)
                    .children(studio_dock),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::models::{ChannelConfig, MixerState};
    use crate::ui::design::tokens::{SIDEBAR_COLLAPSED_PX, SIDEBAR_WIDTH_PX};

    #[test]
    fn vertical_console_geometry_fits_inputs_and_master_rack_cleanly() {
        // 1280px compact window (56px sidebar), 3 mixes -> Master Rack fits 3x102px strips (334px).
        let rack_3 = vertical_master_rack_width(1280.0, SIDEBAR_COLLAPSED_PX, 3);
        assert_eq!(rack_3, 334.0);
        // 5 input strips fit inside the remaining width with zero horizontal overflow at 1280px.
        let strip_5 = vertical_card_width(
            1280.0,
            SIDEBAR_COLLAPSED_PX,
            rack_3 + RACK_GAP_PX,
            5,
            CARD_WIDTH_SIMPLE_PX,
            0.0,
        );
        assert!(strip_5 >= CARD_WIDTH_SIMPLE_PX);
        assert!(strip_5 <= VERTICAL_STRIP_MAX_PX);

        // 2560px ultrawide -> strip caps cleanly at VERTICAL_STRIP_MAX_PX so strips stay sleek.
        assert_eq!(
            vertical_card_width(
                2560.0,
                SIDEBAR_WIDTH_PX,
                334.0 + RACK_GAP_PX,
                5,
                CARD_WIDTH_SIMPLE_PX,
                0.0,
            ),
            VERTICAL_STRIP_MAX_PX
        );

        // NaN guard falls back to base_w cleanly.
        assert_eq!(
            vertical_card_width(
                f32::NAN,
                SIDEBAR_COLLAPSED_PX,
                334.0,
                5,
                CARD_WIDTH_PRO_PX,
                0.0,
            ),
            CARD_WIDTH_PRO_PX
        );
        assert_eq!(
            vertical_card_width(
                1280.0,
                SIDEBAR_COLLAPSED_PX,
                334.0,
                5,
                CARD_WIDTH_PRO_PX,
                f32::NAN,
            ),
            CARD_WIDTH_PRO_PX
        );
    }

    #[test]
    fn potato_divider_and_eight_bus_rack_widths_stay_bounded_and_overflow_free() {
        // 8 Potato buses cap rack width cleanly at RACK_MAX_W_PX on both compact & wide screens.
        assert_eq!(
            vertical_master_rack_width(1280.0, SIDEBAR_COLLAPSED_PX, 8),
            RACK_MAX_W_PX
        );
        assert_eq!(
            vertical_master_rack_width(2560.0, SIDEBAR_WIDTH_PX, 8),
            RACK_MAX_W_PX
        );

        // With Voicemeeter divider width included, computed cards + gaps + divider fit inside avail_w.
        let rack_8 = vertical_master_rack_width(1920.0, SIDEBAR_WIDTH_PX, 8);
        let reserved = rack_8 + RACK_GAP_PX;
        let card_w = vertical_card_width(
            1920.0,
            SIDEBAR_WIDTH_PX,
            reserved,
            6,
            CARD_WIDTH_SIMPLE_PX,
            VM_SECTION_DIVIDER_PX,
        );
        let avail = 1920.0 - SIDEBAR_WIDTH_PX - DECK_PAD_X_PX - reserved;
        let total = 6.0 * card_w + 5.0 * DECK_GAP_PX + VM_SECTION_DIVIDER_PX;
        assert!(card_w > CARD_WIDTH_SIMPLE_PX);
        assert!(total <= avail, "total {total} exceeded avail {avail}");
    }

    #[test]
    fn partition_voicemeeter_strips_separates_hardware_inputs_from_virtual_and_app_strips() {
        let make = |name: &str, kind: ChannelKind, source: AudioSource| {
            ChannelState::from_config(
                ChannelConfig {
                    name: name.into(),
                    kind,
                    input_device_id: None,
                    color_accent: None,
                    source: Some(source),
                },
                0,
            )
        };
        let mic = make("Mic 1", ChannelKind::Mic, AudioSource::DefaultInput);
        let aux_in = make(
            "Line In",
            ChannelKind::Aux,
            AudioSource::InputDevice {
                device_id: "line-1".into(),
            },
        );
        let vaio = make(
            "VAIO",
            ChannelKind::System,
            AudioSource::LoopbackDevice {
                device_id: "vaio-1".into(),
            },
        );
        let app = make(
            "Discord",
            ChannelKind::VoiceChat,
            AudioSource::Application {
                process_name: "discord.exe".into(),
                pid: None,
                isolated_device_id: None,
                isolated_device_name: None,
            },
        );
        let blank = make("Game", ChannelKind::Game, AudioSource::None);
        let refs = vec![&mic, &vaio, &aux_in, &app, &blank];
        let (hw, virt) = partition_voicemeeter_strips(&refs);
        let hw_names: Vec<&str> = hw.iter().map(|c| c.name.as_str()).collect();
        let virt_names: Vec<&str> = virt.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(hw_names, vec!["Mic 1", "Line In"]);
        assert_eq!(virt_names, vec!["VAIO", "Discord", "Game"]);
    }

    #[test]
    fn potato_preset_places_unassigned_hw_input_2_in_hardware_and_app_aux_in_virtual() {
        let mut state = MixerState::voicemeeter_potato_preset(&[]);
        let refs: Vec<&ChannelState> = state.channels.iter().collect();
        let (hw, virt) = partition_voicemeeter_strips(&refs);
        let hw_names: Vec<&str> = hw.iter().map(|c| c.name.as_str()).collect();
        let virt_names: Vec<&str> = virt.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(hw_names, vec!["Mic 1", "HW Input 2", "HW Input 3"]);
        assert_eq!(
            virt_names,
            vec!["VAIO · System", "VAIO Aux · Voice", "VAIO 3 · Music"]
        );

        let hw_input_2 = state
            .channels
            .iter_mut()
            .find(|c| c.name == "HW Input 2")
            .expect("HW Input 2 exists in Potato preset");
        hw_input_2.source = AudioSource::Application {
            process_name: "spotify.exe".into(),
            pid: None,
            isolated_device_id: None,
            isolated_device_name: None,
        };
        let refs: Vec<&ChannelState> = state.channels.iter().collect();
        let (hw, virt) = partition_voicemeeter_strips(&refs);
        let hw_names: Vec<&str> = hw.iter().map(|c| c.name.as_str()).collect();
        let virt_names: Vec<&str> = virt.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(hw_names, vec!["Mic 1", "HW Input 3"]);
        assert_eq!(
            virt_names,
            vec![
                "HW Input 2",
                "VAIO · System",
                "VAIO Aux · Voice",
                "VAIO 3 · Music",
            ]
        );
    }

    #[test]
    fn potato_one_screen_layout_fits_six_strips_and_eight_buses_at_1280px() {
        let rack_w = potato_master_rack_width(1280.0, SIDEBAR_COLLAPSED_PX);
        assert!((372.0..=580.0).contains(&rack_w));
        let reserved = rack_w + POTATO_RACK_GAP_PX;
        let card_w = potato_card_width(
            1280.0,
            SIDEBAR_COLLAPSED_PX,
            reserved,
            6,
            VM_SECTION_DIVIDER_PX,
        );
        assert!((126.0..=POTATO_CARD_MAX_PX).contains(&card_w));
        let avail_workspace = 1280.0 - SIDEBAR_COLLAPSED_PX - POTATO_DECK_PAD_X_PX;
        let strips_total = 6.0 * card_w + 5.0 * POTATO_DECK_GAP_PX + VM_SECTION_DIVIDER_PX;
        assert!(
            rack_w + POTATO_RACK_GAP_PX + strips_total <= avail_workspace,
            "Potato 1-screen layout ({rack_w} + {POTATO_RACK_GAP_PX} + {strips_total}) exceeded {avail_workspace}"
        );

        // At 1920px maximized, strips expand cleanly to eliminate any dead void between strips & Master Section.
        let rack_1920 = potato_master_rack_width(1920.0, SIDEBAR_WIDTH_PX);
        let reserved_1920 = rack_1920 + POTATO_RACK_GAP_PX;
        let card_1920 = potato_card_width(
            1920.0,
            SIDEBAR_WIDTH_PX,
            reserved_1920,
            6,
            VM_SECTION_DIVIDER_PX,
        );
        let avail_1920 = 1920.0 - SIDEBAR_WIDTH_PX - POTATO_DECK_PAD_X_PX;
        let used_1920 =
            6.0 * card_1920 + 5.0 * POTATO_DECK_GAP_PX + VM_SECTION_DIVIDER_PX + reserved_1920;
        assert!(used_1920 <= avail_1920);
        assert!(
            avail_1920 - used_1920 < 12.0,
            "expected zero dead gap at 1920px, got {}px unused",
            avail_1920 - used_1920
        );

        // With 3-4 strips on 1920px or 2560px ultrawide, coupled_console_desk_width hugs strips + rack
        // so zero gap opens between Input Strips and Master Section.
        let card_4 = vertical_card_width(
            1920.0,
            SIDEBAR_WIDTH_PX,
            rack_1920 + RACK_GAP_PX,
            4,
            CARD_WIDTH_SIMPLE_PX,
            0.0,
        );
        assert_eq!(card_4, VERTICAL_STRIP_MAX_PX);
        let strips_4 = 4.0 * card_4 + 3.0 * DECK_GAP_PX;
        let desk_1920_4 = coupled_console_desk_width(strips_4, rack_1920, RACK_GAP_PX, avail_1920);
        assert!((desk_1920_4 - (strips_4 + RACK_GAP_PX + rack_1920)).abs() <= 1.0);
        let desk_2560_2 = coupled_console_desk_width(
            2.0 * VERTICAL_STRIP_MAX_PX + DECK_GAP_PX,
            420.0,
            RACK_GAP_PX,
            2560.0 - SIDEBAR_WIDTH_PX - DECK_PAD_X_PX,
        );
        assert!(desk_2560_2 < 1100.0);

        assert!(potato_console_max_height(PotatoAppsDisplay::InlineBay) <= 720.0);
        assert!(
            potato_console_max_height(PotatoAppsDisplay::CompactPill)
                < potato_console_max_height(PotatoAppsDisplay::InlineBay)
        );
        assert_eq!(
            potato_master_rack_width(f32::NAN, SIDEBAR_COLLAPSED_PX),
            396.0
        );
        assert_eq!(
            potato_card_width(
                f32::NAN,
                SIDEBAR_COLLAPSED_PX,
                reserved,
                6,
                VM_SECTION_DIVIDER_PX
            ),
            POTATO_CARD_MIN_PX
        );
    }
}
