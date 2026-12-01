//! Settings on an iPhone comes up as a page sheet. It rises from the bottom
//! edge on UIKit's own spring and stops under the status bar with its top
//! corners rounded. The window it covers shrinks back into a dimmed card,
//! as a page sheet's presenter does. On the way down both return, and the
//! caller puts the sheet away once they have. GPUI's iOS windows are opaque,
//! so it is the windows that move, not views inside them.

use std::cell::{Cell, RefCell};
use std::ptr::NonNull;
use std::time::Duration;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Imp, Sel};
use objc2::{MainThreadMarker, msg_send, sel};
use objc2_core_foundation::{CGAffineTransform, CGFloat, CGPoint, CGRect, CGSize};
use objc2_foundation::NSTimer;
use objc2_ui_kit::{UIColor, UIView, UIViewAnimationOptions, UIWindow};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// How long a sheet takes to come up or go down: UIKit's sheet spring.
pub const SHEET: Duration = Duration::from_millis(450);

/// Below the status bar: the gap between the safe area and the sheet's top.
const GAP: CGFloat = 10.0;
/// The card the covered window becomes, inset on each side by this much.
const INSET: CGFloat = 16.0;
/// The rounding of the sheet's top and the card's corners.
const CORNER: CGFloat = 26.0;
/// How dark the card goes under the sheet.
const DIM: CGFloat = 0.2;

const IDENTITY: CGAffineTransform =
    CGAffineTransform { a: 1.0, b: 0.0, c: 0.0, d: 1.0, tx: 0.0, ty: 0.0 };

thread_local! {
    /// The covered window and the shade over it, while a sheet is up.
    static COVERED: RefCell<Option<(Retained<UIWindow>, Retained<UIView>)>> =
        const { RefCell::new(None) };
    /// GPUI's own `preferredStatusBarStyle`, which this answers in front of.
    static STATUS_STYLE: Cell<Option<Imp>> = const { Cell::new(None) };
    /// A sheet is up: the status bar is over black, and light.
    static SHEET_UP: Cell<bool> = const { Cell::new(false) };
}

/// `UIStatusBarStyleLightContent`.
const LIGHT_CONTENT: isize = 1;

/// Rises from below the screen to just under the status bar, and pushes
/// the window under it back.
pub fn present(window: &gpui::Window) {
    let Some((main, sheet)) = ui_window(window) else { return };
    let screen = sheet.bounds();
    let top = sheet.safeAreaInsets().top + GAP;
    sheet.setFrame(CGRect {
        origin: CGPoint::new(0.0, top),
        size: CGSize::new(screen.size.width, screen.size.height - top),
    });
    round(&sheet, CORNER, true);
    sheet.setTransform(below(&sheet));
    let covered = covered(&sheet).map(|covered| {
        let shade = UIView::new(main);
        shade.setFrame(covered.bounds());
        shade.setBackgroundColor(Some(&UIColor::blackColor()));
        shade.setAlpha(0.0);
        shade.setUserInteractionEnabled(false);
        covered.addSubview(&shade);
        round(&covered, CORNER, false);
        (covered, shade)
    });
    light_status_bar(&sheet);
    SHEET_UP.set(true);
    let moving = sheet.clone();
    let pushed = covered.clone();
    spring(main, move || {
        restyle(&moving);
        moving.setTransform(IDENTITY);
        if let Some((covered, shade)) = &pushed {
            // It still reaches the status bar, so its style is the one shown.
            restyle(covered);
            covered.setTransform(card(covered, top));
            shade.setAlpha(DIM);
        }
    });
    COVERED.with_borrow_mut(|slot| *slot = covered);
}

/// Sinks below the screen and lets the covered window come forward again;
/// the caller puts the sheet away after [`SHEET`].
pub fn dismiss(window: &gpui::Window) -> Duration {
    let Some((main, sheet)) = ui_window(window) else { return Duration::ZERO };
    let to = below(&sheet);
    let covered = COVERED.with_borrow_mut(Option::take);
    let restored = covered.clone();
    SHEET_UP.set(false);
    spring(main, move || {
        restyle(&sheet);
        if let Some((covered, _)) = &restored {
            restyle(covered);
        }
        sheet.setTransform(to);
        if let Some((covered, shade)) = &restored {
            covered.setTransform(IDENTITY);
            shade.setAlpha(0.0);
        }
    });
    if let Some((covered, shade)) = covered {
        // Once the spring has settled: square again, the shade gone.
        let settle = RcBlock::new(move |_: NonNull<NSTimer>| {
            shade.removeFromSuperview();
            round(&covered, 0.0, false);
        });
        // SAFETY: a one-shot timer on the main run loop; the block runs there.
        let _ = unsafe {
            NSTimer::scheduledTimerWithTimeInterval_repeats_block(
                SHEET.as_secs_f64(),
                false,
                &settle,
            )
        };
    }
    SHEET
}

/// A page sheet's status bar sits over black, so it is light while one is
/// up. GPUI's view controller picks its style from the appearance alone;
/// this answers first while [`SHEET_UP`], and asks GPUI otherwise.
fn light_status_bar(sheet: &UIWindow) {
    if STATUS_STYLE.get().is_some() {
        return;
    }
    // SAFETY: the window's root view controller, read on the main thread.
    let root: Option<Retained<AnyObject>> = unsafe { msg_send![sheet, rootViewController] };
    let Some(method) =
        root.and_then(|root| root.class().instance_method(sel!(preferredStatusBarStyle)))
    else {
        return;
    };
    type Style = unsafe extern "C-unwind" fn(*mut AnyObject, Sel) -> isize;
    // SAFETY: `style` has the method's own signature, and calls on to it.
    let original = unsafe { method.set_implementation(std::mem::transmute::<Style, Imp>(style)) };
    STATUS_STYLE.set(Some(original));
}

/// `-[GPUI's view controller preferredStatusBarStyle]`, while swapped in.
unsafe extern "C-unwind" fn style(this: *mut AnyObject, selector: Sel) -> isize {
    if SHEET_UP.get() {
        return LIGHT_CONTENT;
    }
    let Some(original) = STATUS_STYLE.get() else { return 0 };
    type Style = unsafe extern "C-unwind" fn(*mut AnyObject, Sel) -> isize;
    // SAFETY: the implementation this replaced, called as it was declared.
    unsafe { std::mem::transmute::<Imp, Style>(original)(this, selector) }
}

/// Asks `window`'s view controller for its status bar style again.
fn restyle(window: &UIWindow) {
    // SAFETY: the window's root view controller, on the main thread.
    unsafe {
        let root: Option<Retained<AnyObject>> = msg_send![window, rootViewController];
        if let Some(root) = root {
            let _: () = msg_send![&*root, setNeedsStatusBarAppearanceUpdate];
        }
    }
}

/// The covered window shrunk to a card, its top just above the sheet's.
fn card(covered: &UIWindow, sheet_top: CGFloat) -> CGAffineTransform {
    let size = covered.bounds().size;
    let scale = (size.width - 2.0 * INSET) / size.width;
    // Scaled about its centre, its top comes down by half what it lost.
    let dropped = (1.0 - scale) * size.height / 2.0;
    let ty = (sheet_top - GAP) - dropped;
    CGAffineTransform { a: scale, d: scale, ty, ..IDENTITY }
}

/// Moved down by its own height and where it starts: just out of sight.
fn below(sheet: &UIWindow) -> CGAffineTransform {
    let frame = sheet.frame();
    CGAffineTransform { ty: frame.size.height + frame.origin.y, ..IDENTITY }
}

/// Rounds `view`'s corners with the continuous curve UIKit draws; `top`
/// rounds the two upper ones alone.
fn round(view: &UIView, radius: CGFloat, top: bool) {
    view.setClipsToBounds(radius > 0.0);
    // SAFETY: the view's own layer, configured on the main thread with
    // CALayer's documented properties.
    unsafe {
        let layer: Retained<AnyObject> = msg_send![view, layer];
        let _: () = msg_send![&*layer, setCornerRadius: radius];
        let curve = objc2_foundation::NSString::from_str("continuous");
        let _: () = msg_send![&*layer, setCornerCurve: &*curve];
        // kCALayerMinXMinYCorner | kCALayerMaxXMinYCorner, or all four.
        let corners: usize = if top { 0b0011 } else { 0b1111 };
        let _: () = msg_send![&*layer, setMaskedCorners: corners];
    }
}

/// The window the sheet covers: the scene's other visible one.
fn covered(sheet: &UIWindow) -> Option<Retained<UIWindow>> {
    let scene = sheet.windowScene()?;
    scene.windows().iter().find(|window| !std::ptr::eq(&**window, sheet) && !window.isHidden())
}

/// UIKit's critically damped spring, as its sheets move.
fn spring(main: MainThreadMarker, change: impl Fn() + 'static) {
    let animations = RcBlock::new(change);
    UIView::animateWithSpringDuration_bounce_initialSpringVelocity_delay_options_animations_completion(
        SHEET.as_secs_f64(),
        0.0,
        0.0,
        0.0,
        UIViewAnimationOptions::empty(),
        &animations,
        None,
        main,
    );
}

/// The UIKit window a GPUI window draws in.
fn ui_window(window: &gpui::Window) -> Option<(MainThreadMarker, Retained<UIWindow>)> {
    let main = MainThreadMarker::new()?;
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::UiKit(uikit) = handle.as_raw() else { return None };
    // SAFETY: GPUI's handle names its live UIView, and this is the main thread.
    let view: &UIView = unsafe { uikit.ui_view.cast::<UIView>().as_ref() };
    Some((main, view.window()?))
}
