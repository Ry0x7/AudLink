//! The six sidebar pages plus the mixer channel cards.

pub mod channel_card;
pub mod effects;
pub mod matrix_mixer;
pub mod mixer;
pub mod recorder;
pub mod routing;
pub mod settings;
pub mod soundboard;

use gpui::{div, prelude::*, px, Div, Stateful};

/// Shared "studio air" page scaffold: a scrolling canvas (28px sides, 24px top/bottom) around
/// a centered 1020px column whose sections sit 22px apart.
pub(crate) fn page_scaffold(id: &'static str, column: Div) -> Stateful<Div> {
    div()
        .id(id)
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .overflow_y_scroll()
        .px(px(28.0))
        .py(px(24.0))
        .child(column)
}

/// Centered 1020px page column with 22px section rhythm (pair with [`page_scaffold`]).
pub(crate) fn page_column() -> Div {
    div()
        .w_full()
        .max_w(px(1020.0))
        .mx_auto()
        .flex()
        .flex_col()
        .gap(px(22.0))
}
