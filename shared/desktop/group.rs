//! Corporis desktop. Edit Cordis/shared/desktop/group.rs and run scripts/sync_desktop.py.
//! One settings card with rows, optional actions, notes and warnings.
use super::theme::Theme;
use gpui::{AnyElement, FontWeight, Rgba, SharedString, div, prelude::*, px};

pub(super) const FOOTNOTE: f32 = 11.;
const HEADER: f32 = 14.;
pub(super) const ROW_INSET: f32 = 12.;
pub(super) const CARD_RADIUS: f32 = 12.;

/// How a note under a card reads.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Tone {
    Secondary,
    Danger,
}

/// A titled card of rows, the notes under it, and the buttons that act on
/// all of it.
#[derive(Default)]
pub(super) struct Group {
    pub(super) header: Option<SharedString>,
    pub(super) rows: Vec<AnyElement>,
    pub(super) notes: Vec<(SharedString, Tone)>,
    pub(super) buttons: Vec<AnyElement>,
}

impl Group {
    pub(super) fn new(header: impl Into<SharedString>) -> Self {
        Self { header: Some(header.into()), ..Self::default() }
    }

    pub(super) fn row(mut self, row: impl IntoElement) -> Self {
        self.rows.push(row.into_any_element());
        self
    }

    pub(super) fn note(mut self, text: impl Into<SharedString>) -> Self {
        self.notes.push((text.into(), Tone::Secondary));
        self
    }

    pub(super) fn tone_note(mut self, text: impl Into<SharedString>, tone: Tone) -> Self {
        self.notes.push((text.into(), tone));
        self
    }

    pub(super) fn render(self, theme: Theme) -> AnyElement {
        let count = self.rows.len();
        let card = (count > 0).then(|| {
            div()
                .flex()
                .flex_col()
                .rounded(px(CARD_RADIUS))
                .bg(theme.card)
                .border_1()
                .border_color(fade(theme.separator, 0.6))
                .children(self.rows.into_iter().enumerate().map(|(index, row)| {
                    div().child(row).when(index + 1 < count, |line| {
                        line.child(div().mx(px(ROW_INSET)).h(px(1.)).bg(theme.separator))
                    })
                }))
        });
        div()
            .flex()
            .flex_col()
            .children(self.header.map(|header| {
                div()
                    .pb(px(8.))
                    .text_size(px(HEADER))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child(header)
            }))
            .children(card)
            .when(!self.buttons.is_empty(), |group| {
                group.child(
                    div()
                        .pt(px(8.))
                        .flex()
                        .flex_row()
                        .justify_end()
                        .gap(px(8.))
                        .children(self.buttons),
                )
            })
            .children(self.notes.into_iter().map(|(text, tone)| {
                div()
                    .pt(px(6.))
                    .px(px(ROW_INSET))
                    .text_size(px(FOOTNOTE))
                    .text_color(match tone {
                        Tone::Secondary => theme.secondary,
                        Tone::Danger => theme.danger,
                    })
                    .child(text)
            }))
            .into_any_element()
    }
}

/// `color` at `alpha` of its own opacity.
pub(super) fn fade(color: Rgba, alpha: f32) -> Rgba {
    Rgba { a: color.a * alpha, ..color }
}
