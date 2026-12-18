//! Each built-in plugin as a phone shows it: given the whole screen under
//! its name and Close (`phone-plugin-<name>.png`), the way the workspace
//! lays it out (`canvas.rs`: the column in [`Kind::Plugin`], the chrome
//! over it), over the sample session in `snapshot.rs`.

use std::sync::Arc;

use std::sync::Mutex;

use cordis_plugin::testing::{Blank, FakeShelf};
use cordis_plugin::{FileKind, Host, Tab};
use cordis_ui::phone::{Insets, Phone, Screen};
use cordis_ui::{Kind, Rect, layout};
use cordis_ui_gpui::grouped::ListPhone;
use cordis_ui_gpui::{AccessoryButton, PanelView, PhoneColors};
use gpui::{
    AnyView, AppContext, HeadlessAppContext, IntoElement, ParentElement, Render, Styled, Window,
    div, px, rgb, size,
};

use super::samples::PROJECT;
use super::{Once, Sample, chrome_view, terminal_appearance, tokens_for};
use crate::platform;

/// An iPhone 16 Pro's screen, and the insets its status bar and home
/// indicator take.
const SCREEN: (f32, f32) = (402.0, 874.0);
const INSETS: Insets = Insets { top: 62.0, bottom: 34.0, left: 0.0, right: 0.0 };

pub(super) fn draw(cx: &mut HeadlessAppContext, out: &std::path::Path) {
    let registry = crate::builtins::registry();
    let host: Arc<dyn Host> = Arc::new(Once::default());
    let (width, height) = SCREEN;
    let workspace = cordis_ui::Workspace {
        form: cordis_ui::Form::Phone(Phone {
            screen: Screen::Terminal,
            insets: INSETS,
            ..Default::default()
        }),
        inspector: true,
        ..cordis_ui::Workspace::mac(width, height)
    };
    let Some(column) = layout(&workspace, &[]).region(Kind::Plugin) else { return };
    let shelf = FakeShelf::new(PROJECT);
    for name in ["configs", "results", "src", "tests"] {
        shelf.put(PROJECT, FakeShelf::entry(PROJECT, name, FileKind::Directory, 0));
    }
    for (name, bytes) in [("README.md", 2410), ("pyproject.toml", 1805), ("train.py", 8931)] {
        shelf.put(PROJECT, FakeShelf::entry(PROJECT, name, FileKind::File, bytes));
    }
    for dark in [false, true] {
        for plugin in registry.plugins() {
            let metadata = plugin.metadata();
            let tab = Tab {
                host_id: "sample".into(),
                host_label: "sample".into(),
                lease: Some(Arc::new(Sample)),
                host: Arc::clone(&host),
                surface: Arc::new(Blank {
                    directory: Mutex::new(Some(PROJECT.into())),
                    ..Blank::default()
                }),
                files: Some(shelf.clone()),
            };
            let mut attachment = plugin.attach(tab);
            let canvas = attachment
                .canvas()
                .and_then(|any| any.downcast::<cordis_plugin_draw::Canvas>().ok());
            attachment.shown(true);
            let panel = canvas.is_none().then(|| attachment.inspector());
            let button = AccessoryButton {
                symbol: metadata.symbol.clone(),
                name: metadata.name.clone(),
                showing: true,
                segments: Vec::new(),
                status_meter: false,
                ribbon_size: None,
                ribbon_sweep: false,
                ribbon_transition: false,
                ribbon_idle_color: None,
                ribbon_pulses: Vec::new(),
                hidden: false,
                leading: false,
                shell: false,
            };
            super::draw_in(cx, dark);
            let tokens = phone_tokens(dark);
            cx.update(|cx| {
                cordis_ui_gpui::AppTokens::set(tokens, cx);
                ListPhone { colors: PhoneColors::uikit(dark), bottom: INSETS.bottom }.set(cx);
            });
            let workspace = workspace.clone();
            let window = cx
                .open_window(size(px(width), px(height)), move |_, cx| {
                    cx.set_global(cordis_ui_gpui::PanelSymbols(platform::symbols()));
                    let chrome = cx.new(|_| {
                        let mut chrome = cordis_ui_gpui::ChromeView {
                            accessories: vec![button],
                            ..chrome_view(
                                workspace,
                                vec![cordis_ui::Tab::new("zsh").selected()],
                                Vec::new(),
                            )
                        };
                        chrome.phone.colors = PhoneColors::uikit(dark);
                        chrome
                    });
                    let view: AnyView = match (canvas, panel) {
                        (Some(canvas), _) => canvas.mount(cx),
                        (None, panel) => cx
                            .new(|cx| {
                                let mut view = PanelView::new(platform::symbols(), cx);
                                view.show(panel.unwrap_or_default(), cx);
                                view
                            })
                            .into(),
                    };
                    let surface = tokens.chrome.surface;
                    cx.new(|_| Page { surface, column, plugin: view, chrome: chrome.into() })
                })
                .expect("phone");
            let name = metadata.name.to_lowercase();
            let shade = if dark { "dark" } else { "light" };
            super::capture(
                cx,
                window.into(),
                &out.join(format!("phone-plugin-{name}-{shade}.png")),
                |_, _| {},
            );
            attachment.close();
        }
    }
    cx.update(|cx| cx.remove_global::<ListPhone>());
}

/// The app's tokens as a phone resolves them (`theme::on_phone`): the
/// chrome on UIKit's grouped background, here in its fixed values.
fn phone_tokens(dark: bool) -> cordis_ui_gpui::Tokens {
    let mut tokens = tokens_for(&terminal_appearance(), dark);
    tokens.chrome.surface = if dark { 0x000000 } else { 0xF2F2F7 };
    tokens.chrome.accent = if dark { 0x0A84FF } else { 0x007AFF };
    tokens
}

/// The workspace's root on a phone with a plugin open: the column, then
/// the chrome over it, as `Desktop`'s render orders them.
struct Page {
    surface: u32,
    column: Rect,
    plugin: AnyView,
    chrome: AnyView,
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        let surface = self.surface;
        div()
            .relative()
            .size_full()
            .bg(rgb(surface))
            .child(
                super::scenes::at(self.column)
                    .overflow_hidden()
                    .bg(rgb(surface))
                    .child(self.plugin.clone()),
            )
            .child(self.chrome.clone())
    }
}
