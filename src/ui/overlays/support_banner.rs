//! Non-blocking bottom-right support reminder card shown after 3+ launches.

use gpui::{div, prelude::*, px, Context, Div, FontWeight, MouseButton, Stateful};

use crate::system::settings::SupportPromptAction;
use crate::ui::components::controls::{button, icon_button, primary_button};
use crate::ui::design::icons::{icon, COFFEE, HEART, WIN_CLOSE};
use crate::ui::design::theme::{modal_shadows, opaque, specular_top_rim};
use crate::ui::design::tokens::RADIUS_CARD;
use crate::ui::design::typography::{MONO_FONT_FAMILY, TEXT_CAPTION, TEXT_CONTROL, TEXT_SECTION};
use crate::ui::state::MixerView;

impl MixerView {
    /// Renders a subtle floating support reminder card in the bottom-right corner without blocking
    /// mixer interactions, suppressed whenever full-screen modals or onboarding are open.
    pub(crate) fn render_support_banner(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        if !self.support_banner_visible
            || self.onboarding.is_some()
            || self.help.is_some()
            || self.fx_sheet.is_some()
            || self.apps_modal_channel.is_some()
        {
            return None;
        }

        let p = self.palette();
        let dark = self.is_dark();

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(icon(HEART, 14.0, p.accent))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_family(MONO_FONT_FAMILY)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text_muted)
                            .child(format!(
                                "SUPPORT AUDIORIST · v{}",
                                env!("CARGO_PKG_VERSION")
                            )),
                    ),
            )
            .child(
                icon_button("support-banner-close", WIN_CLOSE, p.text_muted, &p).on_click(
                    cx.listener(|view, _, _, cx| {
                        view.dismiss_support_banner(SupportPromptAction::Later, cx);
                    }),
                ),
            );

        let ctas = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                primary_button("support-banner-sponsors", "GitHub Sponsors", &p)
                    .flex_1()
                    .on_click(cx.listener(|view, _, _, cx| view.open_github_sponsors(cx))),
            )
            .child(
                button("support-banner-kofi", Some(COFFEE), "Ko-fi", &p)
                    .h(px(30.0))
                    .flex_1()
                    .justify_center()
                    .on_click(cx.listener(|view, _, _, cx| view.open_kofi(cx))),
            );

        let footer = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .text_size(px(TEXT_CAPTION))
            .text_color(p.text_muted)
            .child(
                div()
                    .id("support-banner-later")
                    .cursor_pointer()
                    .hover(|s| s.text_color(p.text_primary))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.dismiss_support_banner(SupportPromptAction::Later, cx);
                    }))
                    .child("Maybe later"),
            )
            .child(div().child("·"))
            .child(
                div()
                    .id("support-banner-never")
                    .cursor_pointer()
                    .hover(|s| s.text_color(p.text_primary))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.dismiss_support_banner(SupportPromptAction::Never, cx);
                    }))
                    .child("Don't show again"),
            );

        Some(
            div()
                .id("support-banner")
                .absolute()
                .bottom(px(16.0))
                .right(px(16.0))
                .w(px(364.0))
                .overflow_hidden()
                .rounded(px(RADIUS_CARD))
                .bg(opaque(p.bg_elevated))
                .border_1()
                .border_color(p.border_default)
                .shadow(modal_shadows(dark))
                .flex()
                .flex_col()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(div().h(px(1.0)).w_full().bg(specular_top_rim(dark)))
                .child(
                    div()
                        .p(px(14.0))
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(header)
                        .child(
                            div()
                                .text_size(px(TEXT_SECTION))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text_primary)
                                .child("Enjoying Audiorist?"),
                        )
                        .child(
                            div()
                                .text_size(px(TEXT_CONTROL))
                                .text_color(p.text_secondary)
                                .child("Audiorist is free, MIT open source, and built solo. Support ongoing updates on GitHub Sponsors or Ko-fi."),
                        )
                        .child(ctas)
                        .child(footer),
                ),
        )
    }
}
