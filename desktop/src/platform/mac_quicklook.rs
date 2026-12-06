//! Quick Look on a Mac: the panel Finder's space bar opens (`QuickLook.swift`'s
//! `MacPanel`). The files are on this machine already; the panel draws them
//! with whatever previewer their type has.

use std::cell::RefCell;

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_foundation::{NSObject, NSObjectProtocol, NSString, NSURL};

// `QLPreviewPanel` lives in Quartz (QuickLookUI); nothing else here links it.
#[link(name = "Quartz", kind = "framework")]
unsafe extern "C" {}

thread_local! {
    /// The panel's data source. The panel does not keep it.
    static SOURCE: RefCell<Option<Retained<PreviewSource>>> = const { RefCell::new(None) };
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and this class
    // implements no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CordisQuickLookSource"]
    #[ivars = Vec<Retained<NSURL>>]
    struct PreviewSource;

    unsafe impl NSObjectProtocol for PreviewSource {}

    impl PreviewSource {
        #[unsafe(method(numberOfPreviewItemsInPreviewPanel:))]
        fn count(&self, _panel: Option<&AnyObject>) -> isize {
            isize::try_from(self.ivars().len()).unwrap_or(isize::MAX)
        }

        /// An `NSURL` is a preview item. The source keeps it alive.
        #[unsafe(method(previewPanel:previewItemAtIndex:))]
        fn item(&self, _panel: Option<&AnyObject>, index: isize) -> *mut AnyObject {
            usize::try_from(index)
                .ok()
                .and_then(|index| self.ivars().get(index))
                .map_or(std::ptr::null_mut(), |url| Retained::as_ptr(url).cast_mut().cast())
        }
    }
);

impl PreviewSource {
    fn new(marker: MainThreadMarker, urls: Vec<Retained<NSURL>>) -> Retained<Self> {
        let this = Self::alloc(marker).set_ivars(urls);
        // SAFETY: `init` on an NSObject subclass whose ivars are set.
        unsafe { msg_send![super(this), init] }
    }
}

fn panel_class() -> Option<&'static AnyClass> {
    AnyClass::get(c"QLPreviewPanel")
}

/// Shows `paths` in the panel, the first one current. Empty closes the
/// panel and answers whether it was open. Main thread only.
pub(crate) fn quick_look(paths: &[String]) -> bool {
    let (Some(marker), Some(class)) = (MainThreadMarker::new(), panel_class()) else {
        return false;
    };
    if paths.is_empty() {
        return close(class);
    }
    let urls = paths.iter().map(|path| NSURL::fileURLWithPath(&NSString::from_str(path))).collect();
    let source = PreviewSource::new(marker, urls);
    // SAFETY: `sharedPreviewPanel` is QLPreviewPanel's class accessor; the
    // messages below are the panel's documented ones, sent on the main thread.
    unsafe {
        let panel: Option<Retained<AnyObject>> = msg_send![class, sharedPreviewPanel];
        let Some(panel) = panel else { return false };
        let _: () = msg_send![&panel, setDataSource: &*source];
        let _: () = msg_send![&panel, reloadData];
        let _: () = msg_send![&panel, setCurrentPreviewItemIndex: 0isize];
        let _: () = msg_send![&panel, makeKeyAndOrderFront: Option::<&AnyObject>::None];
        let _: () = msg_send![&panel, refreshCurrentPreviewItem];
    }
    SOURCE.with(|kept| *kept.borrow_mut() = Some(source));
    true
}

/// Orders the panel out, without making one that was never shown.
fn close(class: &AnyClass) -> bool {
    // SAFETY: QLPreviewPanel's class methods and NSWindow's `isVisible` and
    // `orderOut:`, on the main thread.
    unsafe {
        let exists: bool = msg_send![class, sharedPreviewPanelExists];
        if !exists {
            return false;
        }
        let panel: Option<Retained<AnyObject>> = msg_send![class, sharedPreviewPanel];
        let Some(panel) = panel else { return false };
        let visible: bool = msg_send![&panel, isVisible];
        if visible {
            let _: () = msg_send![&panel, orderOut: Option::<&AnyObject>::None];
        }
        visible
    }
}
