//! Desktop command and context menus, drawn from the core's menu entries in
//! GPUI on every platform (`Chrome::MENU_*`): a window per menu, sized to its
//! rows, with nothing highlighted until the pointer or a key says so. A
//! submenu cascades beside the row that opens it, in a window of its own.
//! A menu is a popover in its owner's ink — over a workspace, its terminal
//! theme's surface, with the theme's accent for the highlight.
mod layout;

use std::time::Duration;

use cordis_desktop_core::tab_menu::Entry;
use cordis_ui::{Chrome, Icon, Rect};
use cordis_ui_gpui::menu::{Layer, menu_mark, menu_surface, surface_fill};
use cordis_ui_gpui::{Ink, SYSTEM_FONT};
use gpui::{
    AnyWindowHandle, App, AppContext, Bounds, Context, DisplayId, Entity, FocusHandle,
    KeyDownEvent, Pixels, Point, Role, ScrollHandle, Subscription, Window,
    WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, div, point, prelude::*,
    px, rgb, size,
};
use tokio::sync::oneshot;

/// How long a menu waits, after one of its windows lets go of the keyboard,
/// for another of them to take it before it closes: a click in a submenu
/// moves the keyboard there.
const SETTLE: Duration = Duration::from_millis(150);

pub(crate) struct Anchor {
    control: Bounds<Pixels>,
    above: bool,
    align_right: bool,
}

impl Anchor {
    pub(crate) fn at(position: Point<Pixels>) -> Self {
        Self {
            control: Bounds::new(position, size(px(0.), px(0.))),
            above: false,
            align_right: false,
        }
    }
    #[cfg(windows)]
    pub(crate) fn below(control: Bounds<Pixels>) -> Self {
        Self { control, above: false, align_right: true }
    }
    #[cfg(windows)]
    pub(crate) fn button(rect: cordis_ui::Rect, above: bool) -> Self {
        Self {
            control: Bounds::new(
                point(px(rect.x), px(rect.y)),
                size(px(rect.width), px(rect.height)),
            ),
            above,
            align_right: true,
        }
    }
    pub(crate) fn show(
        self,
        entries: &[Entry],
        owner: &Window,
        cx: &mut App,
    ) -> oneshot::Receiver<usize> {
        let display = owner.display(cx);
        let mut anchor = self;
        anchor.control.origin += owner.bounds().origin;
        anchor.show_on_screen(entries, display, Some(owner.window_handle()), cx)
    }
    pub(crate) fn show_on_screen(
        self,
        entries: &[Entry],
        display: Option<std::rc::Rc<dyn gpui::PlatformDisplay>>,
        owner: Option<AnyWindowHandle>,
        cx: &mut App,
    ) -> oneshot::Receiver<usize> {
        let (answer, choice) = oneshot::channel();
        let Some(display) = display.filter(|_| !entries.is_empty()) else {
            return choice;
        };
        let screen = rect(display.visible_bounds());
        let bounds = self.place(entries, screen, cx);
        // The app's material, whatever opened the menu: a workspace, a plugin's
        // panel, Settings, the menu bar's icon.
        let glass = crate::theme::current(cx).glass.is_some();
        let menu = cx
            .new(|_| Menu { glass, ..Menu::new(entries.to_vec(), bounds, screen, answer, owner) });
        let opened = cx.open_window(options(bounds, Some(display.id()), true, glass), {
            let menu = menu.clone();
            move |window, cx| cx.new(|cx| MenuWindow::new(menu, 0, window, cx))
        });
        if let Ok(window) = opened {
            menu.update(cx, |menu, _| menu.levels[0].window = Some(window.into()));
        }
        choice
    }

    /// Where the menu opens: under the anchor, or over it when asked or
    /// when there is no room under it, and on the screen.
    fn place(&self, entries: &[Entry], screen: Rect, cx: &App) -> Bounds<Pixels> {
        let width = layout::width(entries, &measurer(cx)).min(screen.width);
        let height = layout::height(entries).min(screen.height);
        let control = rect(self.control);
        let x = if self.align_right { control.x + control.width - width } else { control.x };
        let below = control.y + control.height;
        let above = control.y - height;
        let bottom = screen.y + screen.height;
        let y = if (self.above || below + height > bottom) && above >= screen.y {
            above
        } else {
            below
        };
        let x = x.clamp(screen.x, (screen.x + screen.width - width).max(screen.x));
        let y = y.clamp(screen.y, (bottom - height).max(screen.y));
        Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
    }
}

fn rect(bounds: Bounds<Pixels>) -> Rect {
    Rect {
        x: f32::from(bounds.origin.x),
        y: f32::from(bounds.origin.y),
        width: f32::from(bounds.size.width),
        height: f32::from(bounds.size.height),
    }
}

/// A menu's window: a pop-up that keeps the keyboard only when `focus` —
/// a submenu leaves it with the menu it cascades from.
pub(crate) fn options(
    bounds: Bounds<Pixels>,
    display: Option<DisplayId>,
    focus: bool,
    glass: bool,
) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        display_id: display,
        titlebar: None,
        kind: WindowKind::PopUp,
        focus,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: background(glass),
        ..Default::default()
    }
}

/// Clear round the menu's corners, where the platform can draw that.
fn background(glass: bool) -> WindowBackgroundAppearance {
    #[cfg(windows)]
    if crate::platform::opaque_required() {
        return WindowBackgroundAppearance::Opaque;
    }
    if glass {
        WindowBackgroundAppearance::Blurred
    } else {
        WindowBackgroundAppearance::Transparent
    }
}

/// A title's width in the menu's type.
fn measurer(cx: &App) -> impl Fn(&str) -> f32 + use<> {
    let text = cx.text_system().clone();
    let font = text.resolve_font(&gpui::font(SYSTEM_FONT));
    let size = px(Chrome::MENU_TEXT);
    move |title: &str| {
        title
            .chars()
            .map(|ch| text.advance(font, size, ch).map_or(0.0, |advance| f32::from(advance.width)))
            .sum()
    }
}

/// One open menu: the root, or a submenu cascading from the row `opened`
/// names in the level before it.
struct Level {
    entries: Vec<Entry>,
    highlighted: Option<usize>,
    /// The row whose submenu is the next level.
    opened: Option<usize>,
    /// Where it is on the screen.
    bounds: Bounds<Pixels>,
    window: Option<AnyWindowHandle>,
    scroll: ScrollHandle,
}

impl Level {
    fn new(entries: Vec<Entry>, bounds: Bounds<Pixels>) -> Self {
        Self {
            entries,
            highlighted: None,
            opened: None,
            bounds,
            window: None,
            scroll: ScrollHandle::new(),
        }
    }

    fn first(&self) -> Option<usize> {
        self.entries.iter().position(enabled)
    }
}

fn enabled(entry: &Entry) -> bool {
    match entry {
        Entry::Item { enabled, .. } => *enabled,
        Entry::Submenu { entries, .. } => !entries.is_empty(),
        Entry::Separator => false,
    }
}

/// The menu and its open submenus, and who hears the choice.
pub(crate) struct Menu {
    levels: Vec<Level>,
    screen: Rect,
    answer: Option<oneshot::Sender<usize>>,
    owner: Option<AnyWindowHandle>,
    /// Whether its windows were opened over the system's blur, as the app
    /// was glass then: the menu is then its material, at the opacity the
    /// app's style has now. A window's material is fixed when it opens.
    glass: bool,
}

impl Menu {
    fn new(
        entries: Vec<Entry>,
        bounds: Bounds<Pixels>,
        screen: Rect,
        answer: oneshot::Sender<usize>,
        owner: Option<AnyWindowHandle>,
    ) -> Self {
        Self {
            levels: vec![Level::new(entries, bounds)],
            screen,
            answer: Some(answer),
            owner,
            glass: false,
        }
    }

    /// The pointer entered or left row `index` of the menu `depth` deep. An
    /// enabled row is highlighted, and a submenu's opens beside it; another
    /// row closes a submenu that is open. A row the pointer left keeps its
    /// highlight only while its submenu is open.
    fn hover(&mut self, depth: usize, index: usize, entered: bool, cx: &mut Context<Self>) {
        let Some(entry) = self.levels.get(depth).and_then(|level| level.entries.get(index)) else {
            return;
        };
        if !entered {
            let level = &mut self.levels[depth];
            if level.highlighted == Some(index) && level.opened != Some(index) {
                level.highlighted = None;
                cx.notify();
            }
            return;
        }
        let on = enabled(entry);
        let submenu = on && matches!(entry, Entry::Submenu { .. });
        if self.levels[depth].opened != Some(index) {
            self.close_from(depth + 1, cx);
            if submenu {
                self.open(depth, index, false, cx);
            }
        }
        self.levels[depth].highlighted = on.then_some(index);
        cx.notify();
    }

    /// Row `index` of the menu `depth` deep was chosen: an item answers and
    /// closes the menu; a submenu opens, its first row highlighted when the
    /// keyboard chose it.
    fn press(&mut self, depth: usize, index: usize, keyboard: bool, cx: &mut Context<Self>) {
        let Some(entry) = self.levels.get(depth).and_then(|level| level.entries.get(index)) else {
            return;
        };
        match entry {
            Entry::Item { enabled: true, choice, .. } => {
                if let Some(answer) = self.answer.take() {
                    let _ = answer.send(*choice);
                }
                self.close(true, cx);
            }
            Entry::Submenu { entries, .. } if !entries.is_empty() => {
                if self.levels[depth].opened != Some(index) {
                    self.close_from(depth + 1, cx);
                    self.open(depth, index, keyboard, cx);
                } else if keyboard && let Some(child) = self.levels.get_mut(depth + 1) {
                    child.highlighted = child.first();
                }
                cx.notify();
            }
            _ => {}
        }
    }

    /// Row `index`'s submenu as the next level, placed beside the row; where
    /// it is on the screen.
    fn cascade(
        &mut self,
        depth: usize,
        index: usize,
        keyboard: bool,
        cx: &App,
    ) -> Option<Bounds<Pixels>> {
        let parent = &self.levels[depth];
        let Some(Entry::Submenu { entries, .. }) = parent.entries.get(index) else { return None };
        let entries = entries.clone();
        let width = layout::width(&entries, &measurer(cx)).min(self.screen.width);
        let height = layout::height(&entries).min(self.screen.height);
        let row = layout::row_top(&parent.entries, index) + f32::from(parent.scroll.offset().y);
        let (x, y) = layout::cascade(rect(parent.bounds), row, (width, height), self.screen);
        let bounds = Bounds::new(point(px(x), px(y)), size(px(width), px(height)));
        let mut level = Level::new(entries, bounds);
        if keyboard {
            level.highlighted = level.first();
        }
        self.levels[depth].opened = Some(index);
        self.levels[depth].highlighted = Some(index);
        self.levels.push(level);
        Some(bounds)
    }

    /// Opens row `index`'s submenu beside it, in a window of its own.
    fn open(&mut self, depth: usize, index: usize, keyboard: bool, cx: &mut Context<Self>) {
        let Some(bounds) = self.cascade(depth, index, keyboard, cx) else { return };
        let child = depth + 1;
        let display = self.levels[0].window.and_then(|window| {
            window.update(cx, |_, window, cx| window.display(cx).map(|d| d.id())).ok().flatten()
        });
        let menu = cx.entity();
        let glass = self.glass;
        // Opened once this update is over: the new window reads the menu.
        cx.defer(move |cx| {
            let wanted =
                menu.read(cx).levels.get(child).is_some_and(|level| level.bounds == bounds);
            if !wanted {
                return;
            }
            let opened = cx.open_window(options(bounds, display, false, glass), {
                let menu = menu.clone();
                move |window, cx| cx.new(|cx| MenuWindow::new(menu, child, window, cx))
            });
            if let Ok(window) = opened {
                menu.update(cx, |menu, cx| match menu.levels.get_mut(child) {
                    Some(level) if level.bounds == bounds => level.window = Some(window.into()),
                    _ => close_window(window.into(), cx),
                });
            }
        });
    }

    /// Closes the submenus `depth` deep and deeper.
    fn close_from(&mut self, depth: usize, cx: &mut App) {
        if depth == 0 || depth >= self.levels.len() {
            return;
        }
        for level in self.levels.drain(depth..) {
            if let Some(window) = level.window {
                close_window(window, cx);
            }
        }
        self.levels[depth - 1].opened = None;
        if let Some(root) = self.levels[0].window {
            cx.defer(move |cx| {
                let _ = root.update(cx, |_, window, _| window.activate_window());
            });
        }
    }

    /// Closes every level unanswered, or after the answer; the window the
    /// menu came from gets the keyboard back when `return_focus`.
    fn close(&mut self, return_focus: bool, cx: &mut App) {
        self.answer.take();
        for level in self.levels.drain(..) {
            if let Some(window) = level.window {
                close_window(window, cx);
            }
        }
        if let Some(owner) = self.owner.filter(|_| return_focus) {
            cx.defer(move |cx| {
                let _ = owner.update(cx, |_, window, _| window.activate_window());
            });
        }
    }

    /// One of the menu's windows let go of the keyboard: unless another of
    /// them has it a moment later, the menu closes unanswered.
    fn settle(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |menu, cx| {
            cx.background_executor().timer(SETTLE).await;
            let _ = menu.update(cx, |menu, cx| {
                let active = menu.levels.iter().filter_map(|level| level.window).any(|window| {
                    window.update(cx, |_, window, _| window.is_window_active()).unwrap_or(false)
                });
                if !active && !menu.levels.is_empty() {
                    menu.close(false, cx);
                }
            });
        })
        .detach();
    }

    /// A key, for the deepest open menu. Whether the menu used it.
    fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let Some(depth) = self.levels.len().checked_sub(1) else { return false };
        let key = event.keystroke.key.as_str();
        let level = &mut self.levels[depth];
        match key {
            "up" | "down" => level.highlighted = step(level, key == "down"),
            "home" => level.highlighted = level.first(),
            "end" => level.highlighted = level.entries.iter().rposition(enabled),
            "enter" | "space" => {
                if let Some(index) = level.highlighted {
                    self.press(depth, index, true, cx);
                }
            }
            "right" => {
                if let Some(index) = level.highlighted
                    && matches!(level.entries[index], Entry::Submenu { .. })
                {
                    self.press(depth, index, true, cx);
                }
            }
            "left" => self.close_from(depth, cx),
            "escape" => self.close(true, cx),
            text if !event.keystroke.modifiers.modified() && text.chars().count() == 1 => {
                level.highlighted = typed(level, text).or(level.highlighted);
            }
            _ => return false,
        }
        if let Some(level) = self.levels.get(depth)
            && let Some(index) = level.highlighted
        {
            level.scroll.scroll_to_item(index);
        }
        cx.notify();
        true
    }
}

/// A menu of `entries` at the screen's top-left, opened along `path` — each
/// step a highlighted row, a submenu's opening beside it — with no windows:
/// what the snapshot draws, and where each level is.
#[cfg(feature = "snapshot")]
pub(crate) fn sample(
    entries: Vec<Entry>,
    path: &[usize],
    cx: &mut App,
) -> (Entity<Menu>, Vec<Bounds<Pixels>>) {
    let screen = Rect { x: 0.0, y: 0.0, width: 1200.0, height: 800.0 };
    let bounds = Anchor::at(point(px(0.), px(0.))).place(&entries, screen, cx);
    let (answer, _) = oneshot::channel();
    let mut menu = Menu::new(entries, bounds, screen, answer, None);
    for (depth, &index) in path.iter().enumerate() {
        if menu.cascade(depth, index, false, cx).is_none() {
            menu.levels[depth].highlighted = Some(index);
        }
    }
    let placed = menu.levels.iter().map(|level| level.bounds).collect();
    (cx.new(|_| menu), placed)
}

/// The next enabled row after the highlighted one, or before it; the first
/// or the last when nothing is highlighted.
fn step(level: &Level, down: bool) -> Option<usize> {
    let len = level.entries.len();
    let Some(start) = level.highlighted else {
        return if down { level.first() } else { level.entries.iter().rposition(enabled) };
    };
    (1..=len)
        .map(|d| if down { (start + d) % len } else { (start + len - d) % len })
        .find(|i| enabled(&level.entries[*i]))
}

/// The next enabled row whose title starts with `text`.
fn typed(level: &Level, text: &str) -> Option<usize> {
    let len = level.entries.len();
    let start = level.highlighted.unwrap_or(len - 1);
    let text = text.to_lowercase();
    (1..=len).map(|d| (start + d) % len).find(|&i| match &level.entries[i] {
        entry @ (Entry::Item { title, .. } | Entry::Submenu { title, .. }) => {
            enabled(entry) && title.to_lowercase().starts_with(&text)
        }
        Entry::Separator => false,
    })
}

/// Closes `window` once the update that asked is over: it may be the
/// window whose event asked.
fn close_window(window: AnyWindowHandle, cx: &mut App) {
    cx.defer(move |cx| {
        let _ = window.update(cx, |_, window, _| window.remove_window());
    });
}

/// One menu window: the level `depth` deep of `menu`.
struct MenuWindow {
    menu: Entity<Menu>,
    depth: usize,
    focus: FocusHandle,
    _subscriptions: [Subscription; 3],
}

impl MenuWindow {
    fn new(menu: Entity<Menu>, depth: usize, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        if menu.read(cx).glass {
            let radius = crate::theme::current(cx).chrome.radius.popover;
            crate::platform::round_corners(window, radius);
        }
        let subscriptions = [
            cx.observe(&menu, |_, _, cx| cx.notify()),
            // Drawn in the app's style as it renders: a theme chosen while
            // it is open repaints it.
            cx.observe_global::<cordis_ui_gpui::AppTokens>(|_, cx| cx.notify()),
            cx.observe_window_activation(window, |this, window, cx| {
                if !window.is_window_active() {
                    this.menu.update(cx, Menu::settle);
                }
            }),
        ];
        Self { menu, depth, focus, _subscriptions: subscriptions }
    }
}

impl Render for MenuWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if this.menu.update(cx, |menu, cx| menu.key(event, cx)) {
                    cx.stop_propagation();
                }
            }))
            .children(level(&self.menu, self.depth, cx))
    }
}

/// The menu `depth` deep, drawn in the app's style — whatever window it
/// opened over: a workspace, Settings, the menu bar's icon — its rows
/// between the padding, in a rounded frame. `None` once it has closed.
pub(crate) fn level(
    menu: &Entity<Menu>,
    depth: usize,
    cx: &App,
) -> Option<gpui::Stateful<gpui::Div>> {
    let tokens = crate::theme::current(cx);
    let ink = tokens.chrome;
    // Over an opaque window, opaque, whatever the style says now.
    let glass = menu.read(cx).glass;
    let tokens = cordis_ui_gpui::Tokens { glass: tokens.glass.filter(|_| glass), ..tokens };
    let level = menu.read(cx).levels.get(depth)?;
    let checks = layout::has_checks(&level.entries);
    let rows: Vec<_> = level
        .entries
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let highlighted = level.highlighted == Some(index);
            row(menu, depth, index, entry, highlighted, checks, ink)
        })
        .collect();
    Some(
        menu_surface(ink, surface_fill(&tokens, Layer::OwnWindow))
            .id(("command-menu", depth))
            .debug_selector(move || format!("command-menu-{depth}"))
            .role(Role::Menu)
            .size_full()
            .flex()
            .flex_col()
            .py(px(Chrome::MENU_PADDING - Chrome::HAIRLINE))
            .font_family(SYSTEM_FONT)
            .text_size(px(Chrome::MENU_TEXT))
            .text_color(rgb(ink.text).opacity(ink.text_alpha))
            .child(
                div()
                    .id(("command-menu-list", depth))
                    .track_scroll(&level.scroll)
                    .flex_1()
                    .min_h(px(0.))
                    .px(px(Chrome::MENU_HIGHLIGHT_INSET - Chrome::HAIRLINE))
                    .overflow_y_scroll()
                    .children(rows),
            ),
    )
}

/// One row: the check column when the menu has one, the title, then its
/// shortcut or its submenu's arrow at the trailing edge.
fn row(
    menu: &Entity<Menu>,
    depth: usize,
    index: usize,
    entry: &Entry,
    highlighted: bool,
    checks: bool,
    ink: Ink,
) -> gpui::AnyElement {
    let (title, checked, submenu) = match entry {
        Entry::Item { title, checked, .. } => (title, *checked, false),
        Entry::Submenu { title, .. } => (title, false, true),
        Entry::Separator => {
            return div()
                .flex_none()
                .h(px(Chrome::MENU_SEPARATOR))
                .px(px(Chrome::MENU_SEPARATOR_INSET - Chrome::MENU_HIGHLIGHT_INSET))
                .flex()
                .items_center()
                .child(
                    div()
                        .w_full()
                        .h(px(Chrome::HAIRLINE))
                        .bg(rgb(ink.separator).opacity(ink.separator_alpha)),
                )
                .into_any_element();
        }
    };
    let on = enabled(entry);
    let (label, shortcut) = layout::split(title);
    // A highlighted row is the highlight under its own words; a disabled
    // row and a shortcut are quiet — a contrast theme's disabled colour.
    let (highlight, on_highlight) = ink.highlight();
    let quiet = match (highlighted, ink.contrast) {
        (true, _) => (on_highlight, Chrome::HIGHLIGHT_SUBTLE_OPACITY),
        (false, Some(colors)) => (colors.disabled, 1.0),
        (false, None) => (ink.subtle, ink.subtle_alpha),
    };
    let text = match (highlighted, on) {
        (true, _) => (on_highlight, 1.0),
        (false, true) => (ink.text, ink.text_alpha),
        (false, false) => quiet,
    };
    let symbols = crate::platform::symbols();
    let (hover, press) = (menu.downgrade(), menu.downgrade());
    div()
        .id(("command-menu-item", index))
        .debug_selector(move || format!("command-menu-item-{depth}-{index}"))
        .role(Role::MenuItem)
        .aria_label(label.to_owned())
        .flex_none()
        .h(px(Chrome::MENU_ROW))
        .px(px(Chrome::MENU_TEXT_INSET - Chrome::MENU_HIGHLIGHT_INSET))
        .flex()
        .items_center()
        .rounded(px(Chrome::MENU_HIGHLIGHT_RADIUS))
        .when(highlighted, |row| row.bg(rgb(highlight)))
        .text_color(rgb(text.0).opacity(text.1))
        .when(checks, |row| {
            row.child(
                div()
                    .debug_selector(move || format!("command-menu-check-{depth}-{index}"))
                    .flex_none()
                    .w(px(Chrome::MENU_CHECK))
                    .when(checked, |column| {
                        column.child(menu_mark(symbols.as_deref(), Icon::Check, text.0, text.1))
                    }),
            )
        })
        .child(div().flex_1().min_w(px(0.)).truncate().child(label.to_owned()))
        .children(shortcut.map(|keys| {
            div()
                .flex_none()
                .pl(px(Chrome::MENU_SHORTCUT_GAP))
                .text_color(rgb(quiet.0).opacity(quiet.1))
                .child(keys.to_owned())
        }))
        .when(submenu, |row| {
            row.child(
                div()
                    .flex_none()
                    .w(px(Chrome::MENU_SUBMENU))
                    .flex()
                    .justify_end()
                    .child(menu_mark(symbols.as_deref(), Icon::ChevronRight, text.0, text.1)),
            )
        })
        .on_hover(move |entered, _, cx| {
            let _ = hover.update(cx, |menu, cx| menu.hover(depth, index, *entered, cx));
        })
        .on_click(move |_, _, cx| {
            let _ = press.update(cx, |menu, cx| menu.press(depth, index, false, cx));
        })
        .into_any_element()
}

#[cfg(all(test, feature = "snapshot"))]
mod tests {
    use super::*;

    /// A menu of `entries` open in a test window, with the channel its
    /// answer comes down.
    fn opened(
        entries: Vec<Entry>,
        cx: &mut gpui::TestAppContext,
    ) -> (Entity<Menu>, oneshot::Receiver<usize>, &mut gpui::VisualTestContext) {
        let (send, reply) = oneshot::channel();
        let screen = Rect { x: 0., y: 0., width: 1200., height: 800. };
        let bounds = Bounds::new(point(px(100.), px(100.)), size(px(200.), px(300.)));
        let menu = cx.new(|_| Menu::new(entries, bounds, screen, send, None));
        let (_, cx) = cx.add_window_view({
            let menu = menu.clone();
            move |window, cx| MenuWindow::new(menu, 0, window, cx)
        });
        cx.run_until_parked();
        (menu, reply, cx)
    }

    fn item(title: &str, choice: usize) -> Entry {
        Entry::Item { title: title.into(), enabled: true, checked: false, choice }
    }

    /// An open menu is drawn in the app's style, and a theme chosen while
    /// it is open repaints it.
    #[gpui::test]
    fn an_open_menu_repaints_in_the_style_the_app_tokens_carry(cx: &mut gpui::TestAppContext) {
        use cordis_ui_gpui::Ink;
        let classic = Ink::for_dark(true).on(0x1E1E1E);
        cx.update(|cx| crate::theme::set_style(classic, None, cx));
        let (_, _, cx) = opened(vec![item("Copy", 1)], cx);
        let filled = |cx: &mut gpui::VisualTestContext, surface: u32| {
            let bounds = cx.debug_bounds("command-menu-0").expect("drawn");
            let fill: gpui::Hsla = rgb(surface).into();
            cx.update(|window, _| {
                let at = bounds.center().scale(window.scale_factor());
                window.painted_quads().iter().any(|quad| {
                    quad.background.as_solid() == Some(fill) && quad.bounds.contains(&at)
                })
            })
        };
        assert!(filled(cx, classic.surface));
        let soft = Ink::for_dark(false).on(0xF7F8FA);
        cx.update(|_, cx| crate::theme::set_style(soft, None, cx));
        cx.run_until_parked();
        assert!(filled(cx, soft.surface) && !filled(cx, classic.surface));
    }

    #[gpui::test]
    fn keyboard_selection_returns_the_nested_action_index(cx: &mut gpui::TestAppContext) {
        let entries = vec![Entry::Submenu {
            title: "File".into(),
            entries: vec![
                Entry::Item { title: "Closed".into(), enabled: false, checked: false, choice: 8 },
                Entry::Separator,
                Entry::Item { title: "Open".into(), enabled: true, checked: true, choice: 19 },
            ],
        }];
        let (_, mut reply, cx) = opened(entries, cx);
        cx.simulate_keystrokes("down right left right enter");
        assert_eq!(reply.try_recv().ok(), Some(19));
    }

    #[gpui::test]
    fn escape_cancels_without_choosing_the_highlighted_entry(cx: &mut gpui::TestAppContext) {
        let (_, mut reply, cx) = opened(vec![item("Quit", 1)], cx);
        cx.simulate_keystrokes("down escape");
        assert!(matches!(reply.try_recv(), Err(oneshot::error::TryRecvError::Closed)));
    }

    #[gpui::test]
    fn nothing_is_highlighted_until_the_pointer_or_a_key_says_so(cx: &mut gpui::TestAppContext) {
        let (menu, mut reply, cx) = opened(vec![item("Copy", 1), item("Paste", 2)], cx);
        cx.update(|_, cx| assert_eq!(menu.read(cx).levels[0].highlighted, None));
        cx.simulate_keystrokes("enter");
        assert!(matches!(reply.try_recv(), Err(oneshot::error::TryRecvError::Empty)));
        let paste = cx.debug_bounds("command-menu-item-0-1").expect("paste");
        cx.simulate_mouse_move(paste.center(), None, gpui::Modifiers::none());
        cx.run_until_parked();
        cx.update(|_, cx| assert_eq!(menu.read(cx).levels[0].highlighted, Some(1)));
        cx.simulate_keystrokes("up");
        cx.update(|_, cx| assert_eq!(menu.read(cx).levels[0].highlighted, Some(0)));
    }

    #[gpui::test]
    fn a_check_column_is_drawn_only_in_a_menu_with_a_checked_row(cx: &mut gpui::TestAppContext) {
        let (_, _, plain) = opened(vec![item("Copy", 1)], cx);
        assert!(plain.debug_bounds("command-menu-check-0-0").is_none());
        let checked = Entry::Item { title: "Wrap".into(), enabled: true, checked: true, choice: 2 };
        let (_, _, marked) = opened(vec![item("Copy", 1), checked], cx);
        let column = marked.debug_bounds("command-menu-check-0-0").expect("column");
        assert_eq!(column.size.width, px(Chrome::MENU_CHECK));
    }

    #[gpui::test]
    fn a_submenu_cascades_beside_its_row_instead_of_replacing_the_menu(
        cx: &mut gpui::TestAppContext,
    ) {
        let entries = vec![
            item("Copy", 1),
            Entry::Separator,
            Entry::Submenu { title: "Split".into(), entries: vec![item("Right", 7)] },
        ];
        let (menu, mut reply, cx) = opened(entries, cx);
        let split = cx.debug_bounds("command-menu-item-0-2").expect("split");
        cx.simulate_mouse_move(split.center(), None, gpui::Modifiers::none());
        cx.run_until_parked();
        cx.update(|_, cx| {
            let menu = menu.read(cx);
            assert_eq!(menu.levels.len(), 2, "the root stays open beside its submenu");
            let (root, child) = (rect(menu.levels[0].bounds), rect(menu.levels[1].bounds));
            assert_eq!(child.x, root.x + root.width - Chrome::MENU_CASCADE_OVERLAP);
            assert_eq!(child.y, root.y + Chrome::MENU_ROW + Chrome::MENU_SEPARATOR);
            assert!(menu.levels[1].window.is_some(), "in a window of its own");
            assert_eq!(menu.levels[1].highlighted, None);
        });
        cx.simulate_keystrokes("down enter");
        assert_eq!(reply.try_recv().ok(), Some(7));
    }
}
