//! The workspace's side columns keep the width they were dragged to, where
//! the SwiftUI app keeps it (`@AppStorage` in `WorkspaceView`), so either
//! app opens with the width left in the other.

use objc2_foundation::{NSString, NSUserDefaults};
use tether_ui::Side;

fn key(side: Side) -> &'static str {
    match side {
        Side::Leading => "workspace.tabSidebarWidth",
        Side::Trailing => "workspace.inspectorWidth",
    }
}

/// The width left last, or `None` when none was kept.
pub fn column_width(side: Side) -> Option<f32> {
    let defaults = NSUserDefaults::standardUserDefaults();
    let key = NSString::from_str(key(side));
    defaults.objectForKey(&key)?;
    let width = defaults.doubleForKey(&key) as f32;
    width.is_finite().then_some(width)
}

pub fn keep_column_width(side: Side, width: f32) {
    let defaults = NSUserDefaults::standardUserDefaults();
    defaults.setDouble_forKey(f64::from(width), &NSString::from_str(key(side)));
}
