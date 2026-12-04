//! Find in the terminal, on the host bar: a field, where the chosen match
//! is among how many, the way to the newer and the older, and the way out.
//! The host runs the search; the bar only asks and says.

use gpui::{ClickEvent, Context, Entity, Stateful, Subscription, Window, div, prelude::*, px};
use tether_ui::{Chrome, Icon};

use super::{ChromeEvent, ChromeView};
use crate::editing::Op;
use crate::field::{FieldEvent, FormStyle, TextField};
use crate::icons::{Style, icon};
use crate::paint::{hit, named, tip};

/// The width the field takes on the bar.
const FIELD_WIDTH: f32 = 180.0;

/// A search being typed on the host bar.
pub struct Finding {
    field: Entity<TextField>,
    /// The chosen match, from 1, and how many there are; `None` before a
    /// needle is typed.
    pub count: Option<(usize, usize)>,
    _events: Subscription,
}

impl ChromeView {
    /// The host bar becomes a find field holding `seed`, selected. Asked
    /// again while it is up, the field takes the keyboard back.
    pub fn begin_find(&mut self, seed: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(finding) = &self.finding {
            let field = finding.field.clone();
            field.update(cx, |field, cx| {
                window.focus(field.focus_handle(), cx);
                field.apply(Op::SelectAll, cx);
            });
            return;
        }
        let ink = self.ink;
        // A search's field: it reports as it is typed, and stays when the
        // terminal takes the keyboard back.
        let style = FormStyle {
            placeholder: String::new(),
            secure: false,
            subtle: ink.subtle,
            subtle_alpha: ink.subtle_alpha,
            leading: true,
        };
        let field = cx.new(|cx| {
            let mut field = TextField::form(seed, style, ink.text, ink.accent, cx);
            field.apply(Op::SelectAll, cx);
            field
        });
        let focus = field.read(cx).focus_handle().clone();
        window.focus(&focus, cx);
        let events = cx.subscribe_in(&field, window, |this, _, event: &FieldEvent, _, cx| {
            let event = match event {
                FieldEvent::Changed(text) => ChromeEvent::Find(text.clone()),
                // Return goes on, older; the bar stays.
                FieldEvent::Submit(_) => ChromeEvent::FindStep { older: true },
                FieldEvent::Cancel => {
                    this.finding = None;
                    ChromeEvent::FindEnded
                }
            };
            cx.emit(event);
            cx.notify();
        });
        self.finding = Some(Finding { field, count: None, _events: events });
        cx.notify();
    }

    /// What the search found: the chosen match from 1, and how many.
    pub fn set_find_count(&mut self, count: Option<(usize, usize)>, cx: &mut Context<Self>) {
        if let Some(finding) = &mut self.finding
            && finding.count != count
        {
            finding.count = count;
            cx.notify();
        }
    }

    /// The bar is the host's again.
    pub fn end_find(&mut self, cx: &mut Context<Self>) {
        if self.finding.take().is_some() {
            cx.notify();
        }
    }
}

/// The find group, in place of the host cluster while a search is up.
pub(super) fn find_bar(
    view: &ChromeView,
    finding: &Finding,
    height: f32,
    cx: &mut Context<ChromeView>,
) -> gpui::Div {
    let ink = view.ink;
    let symbols = view.symbols.as_deref();
    let count = match finding.count {
        Some((_, 0)) => "0".to_owned(),
        Some((chosen, total)) => format!("{chosen}/{total}"),
        None => String::new(),
    };
    div()
        .flex()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(Chrome::SPACE_INLINE))
        .h(px(height))
        .px(px(Chrome::SPACE_SMALL))
        .child(icon(symbols, Icon::Search, Style::Accessory, ink.subtle, ink.subtle_alpha))
        .child(div().w(px(FIELD_WIDTH)).child(finding.field.clone()))
        .child(named(&ink, &count, Chrome::DETAIL, false, true))
        .child(step(view, "find-newer", Icon::ChevronUp, "Previous", false, height, cx))
        .child(step(view, "find-older", Icon::ChevronDown, "Next", true, height, cx))
        .child(button(
            view,
            "find-end",
            Icon::Close,
            "Close",
            height,
            cx.listener(|this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.finding = None;
                cx.emit(ChromeEvent::FindEnded);
                cx.notify();
            }),
        ))
}

fn step(
    view: &ChromeView,
    id: &'static str,
    symbol: Icon,
    name: &'static str,
    older: bool,
    height: f32,
    cx: &mut Context<ChromeView>,
) -> Stateful<gpui::Div> {
    button(
        view,
        id,
        symbol,
        name,
        height,
        cx.listener(move |_, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            cx.emit(ChromeEvent::FindStep { older });
        }),
    )
}

fn button(
    view: &ChromeView,
    id: &'static str,
    symbol: Icon,
    name: &'static str,
    height: f32,
    click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> Stateful<gpui::Div> {
    let ink = view.ink;
    hit(id, id, false, ink, click)
        .aria_label(name)
        .tooltip(tip(name, ink))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(Chrome::ICON))
        .h(px(height))
        .child(icon(view.symbols.as_deref(), symbol, Style::Symbol, ink.subtle, ink.subtle_alpha))
}
