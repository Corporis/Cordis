//! Metrics the shared chrome matches.
//!
//! The macOS workspace supplies the base metrics. Windows fits its menu
//! and window buttons into the tab row.

/// Shared chrome metrics: one strip, the same on every platform.
pub struct Chrome;

impl Chrome {
    /// Titlebar row on a Mac. Traffic lights are centred in it.
    pub const TAB: f32 = 32.0;
    /// The width of each Windows window button, in logical pixels.
    pub const CAPTION_BUTTON_WIDTH: f32 = 46.0;
    /// The leading Windows application menu button.
    pub const APP_MENU_WIDTH: f32 = 36.0;
    /// Space to grab the Windows title bar when open tabs fill the strip.
    pub const WINDOWS_DRAG_WIDTH: f32 = 32.0;
    /// A sidebar tab stacks a title and a subtitle.
    pub const TAB_SIDEBAR_ROW: f32 = 36.0;
    /// Host bar under the terminal.
    pub const STATUS: f32 = 24.0;
    /// Width the Mac host paints as traffic lights.
    pub const TRAFFIC_LIGHTS: f32 = 76.0;
    pub const MARGIN: f32 = 12.0;
    pub const TAB_TITLE_WIDTH: f32 = 144.0;
    /// Bounds of a whole horizontal tab, including its icons and padding.
    pub const TAB_MIN_WIDTH: f32 = 96.0;
    pub const TAB_MAX_WIDTH: f32 = 220.0;
    /// The close glyph. The control that holds it is [`Self::ICON`] wide.
    pub const TAB_CLOSE: f32 = 9.0;
    pub const TAB_SIDEBAR_MIN: f32 = 180.0;
    pub const TAB_SIDEBAR_IDEAL: f32 = 220.0;
    pub const TAB_SIDEBAR_MAX: f32 = 320.0;
    pub const INSPECTOR_MIN: f32 = 240.0;
    pub const INSPECTOR_IDEAL: f32 = 280.0;
    pub const INSPECTOR_MAX: f32 = 480.0;
    /// Grab area centred on a column edge. It does not add layout width.
    pub const COLUMN_HANDLE: f32 = 7.0;
    /// Same height as [`Self::TAB`] on a Mac. Zen keeps this strip and drops the chips.
    pub const TITLEBAR: f32 = 32.0;
    pub const WINDOW_MIN_WIDTH: f32 = 760.0;
    pub const WINDOW_MIN_HEIGHT: f32 = 460.0;
    /// The Windows workspace fits narrow and short Snap zones.
    pub const WINDOWS_MIN_WIDTH: f32 = 500.0;
    pub const WINDOWS_MIN_HEIGHT: f32 = 300.0;
    /// The canvas keeps a readable width while the Windows columns contract.
    pub(crate) const WINDOWS_CANVAS_MIN: f32 = 240.0;
    pub const WINDOW_WIDTH: f32 = 1100.0;
    pub const WINDOW_HEIGHT: f32 = 700.0;

    pub const SPACE_TIGHT: f32 = 2.0;
    pub const SPACE_SMALL: f32 = 4.0;
    pub const SPACE_INLINE: f32 = 6.0;
    pub const SPACE_GROUP: f32 = 8.0;
    pub const SPACE_INSET: f32 = 12.0;

    pub const HAIRLINE: f32 = 1.0;
    pub const RULE: f32 = 2.0;
    pub const PRESENCE: f32 = 7.0;
    pub const ICON: f32 = 18.0;
    pub const STATUS_LAMP_HEIGHT: f32 = 7.0;
    pub const STATUS_LAMP_WIDTH: f32 = 25.6;

    /// A row's corners. A selected chip washes the accent through this rect.
    pub const ROW_RADIUS: f32 = 4.0;
    /// A popover's corners — the host picker, a
    /// note: the window's own rounding, so what floats over the terminal reads as the window's.
    pub const POPOVER_RADIUS: f32 = 10.0;
    /// A control's corners — a button, a pop-up, a field: AppKit's regular.
    pub const CONTROL_RADIUS: f32 = 6.0;
    /// The strip above the selected horizontal tab: the tab rises out of
    /// the strip's bottom line and starts this far below its top.
    pub const TAB_LIFT: f32 = 5.0;
    /// The selected tab's top corners.
    pub const TAB_RADIUS: f32 = 7.0;
    /// The curves where the selected tab's sides meet the strip's bottom line.
    pub const TAB_FILLET: f32 = 5.0;
    /// The line between two unselected tabs.
    pub const TAB_SEPARATOR: f32 = 14.0;
    /// How much of the text colour washes the strip around the selected tab:
    /// the tab is the terminal's own fill, the strip a shade off it.
    pub const TAB_STRIP_WASH: f32 = 0.045;
    /// How much of the accent a selected row is washed with.
    pub const SELECTION_OPACITY: f32 = 0.12;
    /// A title's size on a Mac. Horizontal chips draw it at medium weight.
    pub const TITLE: f32 = 12.0;
    /// A detail's size on a Mac.
    pub const DETAIL: f32 = 11.0;

    // A dialog — every `Dialog` — is a popover over the window: its corners
    // are [`Self::POPOVER_RADIUS`], its edge the separator, and its buttons
    // and fields the ones Settings draws.
    /// Its width, a note's: the window narrows it.
    pub const DIALOG_WIDTH: f32 = 340.0;
    /// The app's icon beside its title.
    pub const DIALOG_ICON: f32 = 40.0;
    /// Its content's inset from its edge.
    pub const DIALOG_INSET: f32 = Self::SPACE_INSET + Self::SPACE_SMALL;

    // A menu — context, pop-up and command menus — a popover sized to its
    // rows: its corners are [`Self::POPOVER_RADIUS`].
    /// The padding over its first row and under its last.
    pub const MENU_PADDING: f32 = 5.0;
    /// A row, and its type.
    pub const MENU_ROW: f32 = 24.0;
    pub const MENU_TEXT: f32 = 13.0;
    /// A title's inset from the menu's leading edge, and the space after the
    /// longest row's last column.
    pub const MENU_TEXT_INSET: f32 = 16.0;
    pub const MENU_TRAILING_INSET: f32 = 17.0;
    /// The highlight: inset this far from the menu's sides, with these corners.
    pub const MENU_HIGHLIGHT_INSET: f32 = 5.0;
    pub const MENU_HIGHLIGHT_RADIUS: f32 = 8.0;
    /// A separator's height, and its line's inset from either side.
    pub const MENU_SEPARATOR: f32 = 11.0;
    pub const MENU_SEPARATOR_INSET: f32 = 16.0;
    /// The check column, there only when a row is checked.
    pub const MENU_CHECK: f32 = 14.0;
    /// The submenu arrow's column, and the space before a shortcut.
    pub const MENU_SUBMENU: f32 = 31.0;
    pub const MENU_SHORTCUT_GAP: f32 = 24.0;
    /// How far a submenu overlaps the menu it cascades from.
    pub const MENU_CASCADE_OVERLAP: f32 = 4.0;

    // How strongly a state shows, over whatever ink the style gives: these
    // weigh a colour, they are not colours, so no theme changes them.
    /// A row or button under the pointer: the text colour this faint.
    pub const HOVER_OPACITY: f32 = 0.06;
    /// What cannot be used now — a menu row, a panel button, a caption
    /// button — at this much of its ink.
    pub const DISABLED_OPACITY: f32 = 0.4;
    /// A mark that follows a value — a pop-up's arrows, a link's chevron —
    /// at this much of its ink.
    pub const MARK_OPACITY: f32 = 0.8;
    /// A highlighted row's quieter words: a shortcut, a detail.
    pub const HIGHLIGHT_SUBTLE_OPACITY: f32 = 0.85;
    /// A segmented control's chosen segment: the text colour this faint.
    pub const SEGMENT_RAISE: f32 = 0.16;
    /// A settings card's edge: the separator, this much of it.
    pub const CARD_EDGE: f32 = 0.6;
    /// A Windows caption button: the text colour under the pointer, and
    /// held down.
    pub const CAPTION_HOVER: f32 = 0.10;
    pub const CAPTION_PRESSED: f32 = 0.17;
    /// A status ribbon with nothing to show, and the light that sweeps one
    /// at work.
    pub const RIBBON_IDLE_OPACITY: f32 = 0.55;
    pub const RIBBON_SWEEP_OPACITY: f32 = 0.13;
    /// A tab's meter while it cannot say how far along it is.
    pub const METER_TRACK_OPACITY: f32 = 0.4;

    // Small parts.
    /// A row in a panel the app draws: the inspector's, the file browser's
    /// path and search bars.
    pub const UI_ROW: f32 = 22.0;
    /// A Windows caption button's glyph (Segoe MDL2 Assets).
    pub const CAPTION_GLYPH: f32 = 10.0;
    /// The bar that marks the keyboard's row on glass: its inset from the
    /// row's leading edge, and its width.
    pub const GLASS_INDICATOR_INSET: f32 = 2.0;
    pub const GLASS_INDICATOR_WIDTH: f32 = 2.0;
    /// A card over a pane — a busy pane's spinner — rounds this much.
    pub const CARD_RADIUS: f32 = 12.0;
    /// A text field is never narrower.
    pub const FIELD_MIN_WIDTH: f32 = 80.0;
    /// A field's text set in from a leading prompt while the caret is in it.
    pub const FIELD_LEAD: f32 = 3.0;
    /// A segment of a segmented control that does not fill its row.
    pub const SEGMENT_MIN_WIDTH: f32 = 88.0;
    /// The value beside a stepper, and beside a slider.
    pub const STEPPER_VALUE_WIDTH: f32 = 44.0;
    pub const SLIDER_VALUE_WIDTH: f32 = 40.0;
    /// A slider's rail, and a transfer's progress bar.
    pub const RAIL: f32 = 3.0;
    /// A hairline at half a point: a switch knob's edge.
    pub const HALF_HAIRLINE: f32 = 0.5;
    /// The application menu's button on Windows, and its glyph.
    pub const APP_MENU_BUTTON: f32 = 26.0;
    pub const APP_MENU_GLYPH: f32 = 14.0;
    /// A tab's coloured indicator: its slot, and its dot.
    pub const TAB_INDICATOR: f32 = 11.0;
    pub const TAB_DOT: f32 = 8.0;
    /// The breadcrumb's chevron in the file browser.
    pub const CRUMB_CHEVRON: f32 = 9.0;
    /// A page popup's close glyph, its resize grip and that grip's glyph.
    pub const POPUP_CLOSE_GLYPH: f32 = 15.0;
    pub const POPUP_GRIP: f32 = 22.0;
    pub const POPUP_GRIP_GLYPH: f32 = 11.0;
    /// The command palette: at most this wide and tall, its search row,
    /// and the most a result's detail takes.
    pub const PALETTE_WIDTH: f32 = 480.0;
    pub const PALETTE_HEIGHT: f32 = 340.0;
    pub const PALETTE_SEARCH: f32 = 36.0;
    pub const PALETTE_DETAIL_WIDTH: f32 = 150.0;
    /// The file browser's preview at its tallest.
    pub const PREVIEW_MAX_HEIGHT: f32 = 160.0;
}
