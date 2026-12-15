//! `?` / F1 Guide overlay: five tabs of plain-English feature cards plus the keyboard map.
//! Uses the proven two-sibling backdrop pattern (occluding scrim + card sibling with its own
//! `help_scroll` handle) so wheel events never bleed into the mixer or lock the card.

use std::rc::Rc;
use std::time::Duration;

use gpui::assets::IconName;
use gpui::{
    div, ease_out_quint, prelude::*, px, Animation, AnimationExt, Context, Div, ElementId,
    FontWeight, IntoElement, MouseButton,
};

use crate::ui::components::controls::{button, primary_button, segmented, ViewAction};
use crate::ui::design::icons::{
    brand_mark, icon, AUDIOPHILE_WAVE, EQ_BANDS, FOLDER, GEAR, GLOBE, HEADPHONES, LAYOUT_MATRIX,
    MICROPHONE, MIXER, PAD_GRID, PLUG, PLUS, ROUTING, SHIELD_CHECK, SLIDERS, SPARKLES,
    SPEAKERS_DUAL, SPECTRUM_BARS, SUN, TAPE_REEL, WAVE, WAVEFORM,
};
use crate::ui::design::theme::{modal_shadows, opaque, specular_top_rim, Palette};
use crate::ui::design::tokens::{RADIUS_CARD, RADIUS_CONTROL};
use crate::ui::design::typography::{TEXT_CAPTION, TEXT_CONTROL, TEXT_PAGE_TITLE};
use crate::ui::model::NavPage;
use crate::ui::state::{clamp_scroll_y, MixerView};

/// Guide tabs, in display order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum HelpTab {
    #[default]
    QuickStart,
    MixerAudio,
    FxSpatial,
    VirtualSinks,
    Shortcuts,
}

/// One feature card: glyph, title, plain-English body.
pub struct HelpCard {
    pub icon: IconName,
    pub title: &'static str,
    pub body: &'static str,
}

const fn card(icon: IconName, title: &'static str, body: &'static str) -> HelpCard {
    HelpCard { icon, title, body }
}

const QUICK_START: [HelpCard; 8] = [
    card(WAVE, "Run the Setup Wizard", "Coming from Wave Link, Voicemeeter or starting fresh? Pick your path, outputs, mic and Discord MicFX in four steps. Reopen it anytime with Setup Wizard below."),
    card(SLIDERS, "My Mix vs Stream Mix", "Every channel has two faders: My Mix is what you hear, Stream Mix is what your audience and recordings hear. Link them to move both together."),
    card(LAYOUT_MATRIX, "Wave Link & Potato", "Switch between the calm Wave Link routing matrix and the Voicemeeter Potato studio console right from the Mixer header. Each workspace keeps its own strips, routing and settings."),
    card(HEADPHONES, "Hearing", "The Hearing switch picks what reaches your ears: My Mix, Stream, or Both. Press Space to cycle from anywhere in the console."),
    card(PLUS, "Add a channel", "+ Add Channel captures a running app, a microphone or a device loopback. Real app logos show which program is which."),
    card(MIXER, "Per-App Sub-Mixer", "Virtual strips in Potato show live per-app sliders inline or as a compact Apps pill. Click Open to manage all routed apps in the roomy Apps Modal."),
    card(SUN, "17 Themes", "From Obsidian Pro and Wave Charcoal to Catppuccin, Nord and Dracula, plus custom accent colors. Pick one under Settings."),
    card(SHIELD_CHECK, "Saved State & Updates", "Channels, routing and FX are saved atomically and restored on launch. Update checks stay off until you opt in under Settings."),
];

const MIXER_AUDIO: [HelpCard; 6] = [
    card(SPEAKERS_DUAL, "Dual Output", "Play My Mix on a headset or IEMs and desktop speakers at once. Switch between IEM, Speakers or Both with Ctrl+Shift+O or in Settings."),
    card(AUDIOPHILE_WAVE, "Audiophile Mode", "Bit-transparent 0 dB listening: skips coloration on music channels and prefers 48/96 kHz low-jitter playback with optional Exclusive WASAPI."),
    card(ROUTING, "Custom Output Mixes", "Create up to 8 independent hardware or virtual mixes (e.g. MicFX, OBS VOD, Headphones), each with its own output device, fader, mute and per-channel trims."),
    card(FOLDER, "Voicemeeter Import", "Banana and Potato .xml settings import in one click from the Setup Wizard or Settings, mapping extra buses into Custom Mixes while backing up your current mix first."),
    card(PAD_GRID, "Soundboard", "Trigger clips from pads, send each one to My Mix, Stream or both, and fire them with global hotkeys."),
    card(TAPE_REEL, "Recorder", "Record any mix straight to WAV, then play takes back or open their folder from the Recorder page."),
];

const FX_SPATIAL: [HelpCard; 7] = [
    card(EQ_BANDS, "8-Band EQ", "A high-pass filter plus an 8-band visual EQ with a live response curve."),
    card(SPECTRUM_BARS, "32-Band FFT", "A real-time 32-band spectrum analyzer shows what the selected channel is doing."),
    card(SPARKLES, "Noise Removal", "RNNoise neural suppression removes fans, keyboards and room hum from your mic."),
    card(MICROPHONE, "De-Esser & Dynamics", "Split-band de-essing tames harsh S sounds; gate, compressor and limiter keep levels steady."),
    card(WAVEFORM, "Tone / Pan Pad", "Drag one point to warm or brighten a source and place it left or right."),
    card(GLOBE, "3D / 8D Spatial", "Intellipan places a source around your head; the 8D presets orbit it slowly or spin it club-style."),
    card(PLUG, "VST3, VST2 & CLAP", "Plugins scan and load in the background so the console never freezes. Safe-Boot recovers from a crashing plugin on the next launch."),
];

const VIRTUAL_SINKS: [HelpCard; 4] = [
    card(ROUTING, "Per-App Capture", "Windows Process Loopback captures a single app's audio with no driver install, so it is anti-cheat safe."),
    card(SHIELD_CHECK, "Existing Sinks, Auto-Detected", "Wave Link, Voicemeeter, VB-Cable and Sonar virtual devices are recognized and offered for per-app routing."),
    card(MICROPHONE, "Discord & OBS MicFX", "The Setup Wizard builds a MicFX mix that carries only your processed mic into a virtual cable. Pick that cable as the input in Discord or OBS."),
    card(PLUG, "One VB-Cable Is Enough", "Playback apps use Windows Process Loopback, so a single free VB-Cable covers Discord and OBS MicFX. No extra drivers needed."),
];

const SHORTCUT_CARDS: [HelpCard; 2] = [
    card(
        GEAR,
        "Global Hotkeys",
        "Mic mute, Hearing, Dual Output, recording, Mini Mode, show/hide and sound pads work from any app. Rebind them under Settings.",
    ),
    card(
        SLIDERS,
        "Shift + Scroll Fine-Adjust",
        "Click or drag any fader or slider, double-click to reset, and hold Shift + Scroll to fine-adjust without hijacking page scroll.",
    ),
];

/// `(key cap, gpui key name, shift, action)` rows; tests keep them in sync with the mapper.
pub const SHORTCUTS: [(&str, &str, bool, &str); 10] = [
    ("F1", "f1", false, "Open or close this Guide"),
    (
        "Space",
        "space",
        false,
        "Cycle Hearing: My Mix → Stream → Both",
    ),
    ("M", "m", false, "Mute the selected channel in My Mix"),
    (
        "Shift + M",
        "m",
        true,
        "Mute the selected channel in Stream Mix",
    ),
    ("S", "s", false, "Solo the selected channel"),
    ("L", "l", false, "Link My Mix and Stream faders"),
    ("B", "b", false, "Bypass the selected channel's FX"),
    ("↑ / ↓", "up", false, "Nudge My Mix volume ±1.5 dB"),
    ("← / →", "left", false, "Select the previous / next channel"),
    (
        "Esc",
        "escape",
        false,
        "Close popovers, sheets and this Guide",
    ),
];

impl HelpTab {
    pub const ALL: [Self; 5] = [
        Self::QuickStart,
        Self::MixerAudio,
        Self::FxSpatial,
        Self::VirtualSinks,
        Self::Shortcuts,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::QuickStart => "Quick Start",
            Self::MixerAudio => "Mixer & Audio",
            Self::FxSpatial => "FX & Spatial",
            Self::VirtualSinks => "Virtual Sinks",
            Self::Shortcuts => "Shortcuts",
        }
    }

    pub fn cards(self) -> &'static [HelpCard] {
        match self {
            Self::QuickStart => &QUICK_START,
            Self::MixerAudio => &MIXER_AUDIO,
            Self::FxSpatial => &FX_SPATIAL,
            Self::VirtualSinks => &VIRTUAL_SINKS,
            Self::Shortcuts => &SHORTCUT_CARDS,
        }
    }

    /// `?` / F1 toggle: closed opens on Quick Start, open closes.
    pub const fn toggle(open: Option<Self>) -> Option<Self> {
        match open {
            Some(_) => None,
            None => Some(Self::QuickStart),
        }
    }
}

impl MixerView {
    pub(crate) fn toggle_help(&mut self, cx: &mut Context<Self>) {
        if self.mini_mode || self.onboarding.is_some() {
            return;
        }
        self.help = HelpTab::toggle(self.help);
        if self.help.is_some() {
            self.popover = None;
            self.fx_sheet = None;
            self.sheet_nonce = self.sheet_nonce.wrapping_add(1);
            self.help_scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        }
        cx.notify();
    }

    pub(crate) fn close_help(&mut self, cx: &mut Context<Self>) {
        if self.help.take().is_some() {
            cx.notify();
        }
    }

    fn set_help_tab(&mut self, tab: HelpTab, cx: &mut Context<Self>) {
        if self.help.is_some() && self.help != Some(tab) {
            self.help = Some(tab);
            self.help_scroll.set_offset(gpui::point(px(0.0), px(0.0)));
            cx.notify();
        }
    }

    pub(crate) fn render_help_overlay(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let tab = self.help?;
        let p = self.palette();
        let dark = p.is_dark;

        let header = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(14.0))
            .child(brand_mark(48.0, &p))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(px(TEXT_PAGE_TITLE))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Audiorist Guide"),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_CONTROL))
                            .text_color(p.text_secondary)
                            .child(
                                "Everything Audiorist does, in plain English. Press F1 anytime.",
                            ),
                    ),
            );

        let tabs = segmented(
            "help-tabs",
            HelpTab::ALL
                .into_iter()
                .map(|t| {
                    let act: ViewAction = Rc::new(move |v, cx| v.set_help_tab(t, cx));
                    (t.label().into(), t == tab, act)
                })
                .collect(),
            &p,
            cx,
        );

        // Explicit 2-column rows so cards always span the full modal width; a lone last card
        // gets an invisible flex_1 spacer to keep both columns balanced.
        let grid = tab.cards().chunks(2).fold(
            div().w_full().flex_none().flex().flex_col().gap(px(10.0)),
            |grid, pair| {
                let row = pair.iter().fold(
                    div().w_full().flex_none().flex().flex_row().gap(px(10.0)),
                    |row, c| row.child(help_card(c, &p)),
                );
                grid.child(row.when(pair.len() == 1, |r| r.child(div().flex_1())))
            },
        );
        let body = div()
            .id("help-scroll")
            .w_full()
            .max_h(px(400.0))
            .overflow_y_scroll()
            .track_scroll(&self.help_scroll)
            .on_scroll(cx.listener(|view, _, _, cx| {
                clamp_scroll_y(&view.help_scroll);
                cx.stop_propagation();
            }))
            .pr(px(4.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .when(tab == HelpTab::Shortcuts, |d| d.child(shortcut_table(&p)))
            .child(grid);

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
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        button("help-wizard", Some(WAVE), "Setup Wizard", &p)
                            .h(px(32.0))
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.help = None;
                                v.open_onboarding(cx);
                            })),
                    )
                    .child(
                        button("help-routing", Some(ROUTING), "Open Routing", &p)
                            .h(px(32.0))
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.help = None;
                                v.navigate(NavPage::Routing, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        button("help-settings", Some(GEAR), "Open Settings", &p)
                            .h(px(32.0))
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.help = None;
                                v.navigate(NavPage::Settings, cx);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                primary_button("help-done", "Done", &p)
                    .h(px(32.0))
                    .on_click(cx.listener(|v, _, _, cx| v.close_help(cx))),
            );

        Some(
            div()
                .id("help-layer")
                .absolute()
                .inset_0()
                .child(
                    div()
                        .id("help-backdrop")
                        .absolute()
                        .inset_0()
                        .bg(p.scrim)
                        .occlude()
                        .on_scroll(|_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|v, _, _, cx| v.close_help(cx))),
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
                                .id("help-card")
                                .w(px(720.0))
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
                                        .px(px(28.0))
                                        .py(px(24.0))
                                        .flex()
                                        .flex_col()
                                        .gap(px(16.0))
                                        .child(header)
                                        .child(
                                            div()
                                                .w_full()
                                                .flex_none()
                                                .flex()
                                                .justify_center()
                                                .child(tabs),
                                        )
                                        .child(body)
                                        .child(footer),
                                )
                                .with_animation(
                                    ElementId::Name(
                                        format!("help-anim-{}", self.sheet_nonce).into(),
                                    ),
                                    Animation::new(Duration::from_millis(190))
                                        .with_easing(ease_out_quint()),
                                    |el, delta| el.opacity(0.25 + 0.75 * delta),
                                ),
                        ),
                ),
        )
    }
}

/// Half-row feature card: 38px tinted icon badge, title, wrapped body.
fn help_card(c: &HelpCard, p: &Palette) -> Div {
    div()
        .flex_1()
        .min_w(px(0.0))
        .p(px(14.0))
        .flex()
        .items_start()
        .gap(px(12.0))
        .rounded(px(RADIUS_CARD))
        .bg(p.bg_inset)
        .child(
            div()
                .flex_none()
                .size(px(38.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(RADIUS_CARD))
                .bg(p.accent_subtle)
                .child(icon(c.icon, 20.0, p.accent)),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    div()
                        .text_size(px(TEXT_CONTROL))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(c.title),
                )
                .child(
                    div()
                        .text_size(px(TEXT_CAPTION))
                        .line_height(px(16.0))
                        .text_color(p.text_secondary)
                        .child(c.body),
                ),
        )
}

/// Key-cap table for the console's in-window shortcuts.
fn shortcut_table(p: &Palette) -> Div {
    SHORTCUTS.iter().fold(
        div()
            .w_full()
            .flex_none()
            .flex()
            .flex_col()
            .rounded(px(RADIUS_CARD))
            .bg(p.bg_inset)
            .px(px(14.0))
            .py(px(6.0)),
        |table, (cap, _, _, action)| {
            table.child(
                div()
                    .h(px(34.0))
                    .flex()
                    .items_center()
                    .gap(px(14.0))
                    .child(
                        div().w(px(96.0)).flex_none().child(
                            div()
                                .px(px(8.0))
                                .py(px(3.0))
                                .rounded(px(RADIUS_CONTROL - 2.0))
                                .bg(p.bg_elevated)
                                .text_size(px(TEXT_CAPTION))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(*cap),
                        ),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_CONTROL))
                            .text_color(p.text_secondary)
                            .child(*action),
                    ),
            )
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::model::map_keystroke_to_action;

    #[test]
    fn help_tabs_have_unique_labels_and_content() {
        let labels: std::collections::HashSet<&str> =
            HelpTab::ALL.into_iter().map(HelpTab::label).collect();
        assert_eq!(labels.len(), HelpTab::ALL.len());
        for tab in HelpTab::ALL {
            assert!(!tab.cards().is_empty(), "{tab:?}");
            assert!(tab
                .cards()
                .iter()
                .all(|c| !c.title.is_empty() && !c.body.is_empty()));
        }
        assert_eq!(HelpTab::default(), HelpTab::QuickStart);
    }

    #[test]
    fn help_toggle_opens_on_quick_start_and_closes_from_any_tab() {
        assert_eq!(HelpTab::toggle(None), Some(HelpTab::QuickStart));
        for tab in HelpTab::ALL {
            assert_eq!(HelpTab::toggle(Some(tab)), None);
        }
    }

    #[test]
    fn documented_shortcuts_match_the_live_key_mapper() {
        for (cap, key, shift, _) in SHORTCUTS {
            assert!(map_keystroke_to_action(key, shift).is_some(), "{cap}");
        }
    }
}
