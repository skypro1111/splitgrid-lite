//! Quick Look inside the app: the system's preview panel (QLPreviewPanel),
//! floating over SplitGrid's window, as Finder shows it on Space. The app
//! stays frontmost; Esc closes the panel.
//!
//! The panel asks the responder chain for a controller that feeds it items. A
//! gpui app has none, so the three controller methods are added to the
//! application's and its delegate's classes at first use; the items come from
//! `Source`.

#[cfg(target_os = "macos")]
use std::cell::{Cell, RefCell};
#[cfg(target_os = "macos")]
use std::ffi::CString;
use std::path::Path;

#[cfg(target_os = "macos")]
use objc2::encode::Encode as _;
#[cfg(target_os = "macos")]
use objc2::rc::Retained;
#[cfg(target_os = "macos")]
use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, NSObject, Sel};
#[cfg(target_os = "macos")]
use objc2::{AllocAnyThread, MainThreadMarker, define_class, msg_send, sel};
#[cfg(target_os = "macos")]
use objc2_app_kit::NSApplication;
#[cfg(target_os = "macos")]
use objc2_foundation::{NSString, NSURL};

// QLPreviewPanel lives in QuickLookUI, part of Quartz.
#[cfg(target_os = "macos")]
#[link(name = "Quartz", kind = "framework")]
unsafe extern "C" {}

#[cfg(target_os = "macos")]
thread_local! {
    /// The file shown (main thread only, like the panel).
    static ITEM: RefCell<Option<Retained<NSURL>>> = const { RefCell::new(None) };
    static SOURCE: RefCell<Option<Retained<Source>>> = const { RefCell::new(None) };
    static HOOKED: Cell<bool> = const { Cell::new(false) };
}

#[cfg(target_os = "macos")]
define_class!(
    #[unsafe(super(NSObject))]
    #[name = "SplitGridQuickLookSource"]
    struct Source;

    impl Source {
        #[unsafe(method(numberOfPreviewItemsInPreviewPanel:))]
        fn count(&self, _panel: *mut AnyObject) -> isize {
            ITEM.with_borrow(|i| i.is_some() as isize)
        }

        /// An NSURL is a QLPreviewItem. Returned unretained: ITEM keeps it alive.
        #[unsafe(method(previewPanel:previewItemAtIndex:))]
        fn item(&self, _panel: *mut AnyObject, _index: isize) -> *mut AnyObject {
            ITEM.with_borrow(|i| i.as_ref().map_or(std::ptr::null_mut(), |u| Retained::as_ptr(u).cast_mut().cast()))
        }
    }
);

#[cfg(target_os = "macos")]
fn source() -> Retained<Source> {
    SOURCE.with_borrow_mut(|s| s.get_or_insert_with(|| unsafe { msg_send![Source::alloc(), init] }).clone())
}

#[cfg(target_os = "macos")]
unsafe extern "C-unwind" fn accepts(_this: *mut AnyObject, _cmd: Sel, _panel: *mut AnyObject) -> Bool {
    Bool::YES
}

#[cfg(target_os = "macos")]
unsafe extern "C-unwind" fn begin(_this: *mut AnyObject, _cmd: Sel, panel: *mut AnyObject) {
    let src = source();
    unsafe {
        let _: () = msg_send![panel, setDataSource: &*src];
    }
}

#[cfg(target_os = "macos")]
unsafe extern "C-unwind" fn end(_this: *mut AnyObject, _cmd: Sel, panel: *mut AnyObject) {
    unsafe {
        let _: () = msg_send![panel, setDataSource: std::ptr::null::<AnyObject>()];
    }
}

/// Make the application (and its delegate) the panel's controller.
#[cfg(target_os = "macos")]
fn hook(mtm: MainThreadMarker) {
    if HOOKED.replace(true) {
        return;
    }
    let app = NSApplication::sharedApplication(mtm);
    let mut owners: Vec<*const AnyObject> = vec![Retained::as_ptr(&app).cast()];
    let delegate = app.delegate();
    if let Some(d) = &delegate {
        owners.push(Retained::as_ptr(d).cast());
    }
    let accepts_types = CString::new(format!("{}@:@", Bool::ENCODING)).unwrap_or_default();
    let void_types = c"v@:@";
    for owner in owners {
        unsafe {
            let cls = objc2::ffi::object_getClass(owner).cast_mut();
            if cls.is_null() {
                continue;
            }
            let accepts = std::mem::transmute::<unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> Bool, Imp>(accepts);
            let begin = std::mem::transmute::<unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject), Imp>(begin);
            let end = std::mem::transmute::<unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject), Imp>(end);
            // A class that already has one keeps its own (class_addMethod refuses).
            objc2::ffi::class_addMethod(cls, sel!(acceptsPreviewPanelControl:), accepts, accepts_types.as_ptr());
            objc2::ffi::class_addMethod(cls, sel!(beginPreviewPanelControl:), begin, void_types.as_ptr());
            objc2::ffi::class_addMethod(cls, sel!(endPreviewPanelControl:), end, void_types.as_ptr());
        }
    }
}

/// Preview `path` in Quick Look on macOS, or open with the default viewer on Windows.
#[cfg(not(target_os = "macos"))]
pub fn show(path: &Path) -> bool {
    crate::platform::quick_look_show(path)
}

/// Preview `path` in the panel over the window (switching to it when the
/// panel is already open). False when the panel is unavailable or didn't take
/// our items; an Objective-C exception counts as that, not a crash.
#[cfg(target_os = "macos")]
pub fn show(path: &Path) -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    let Some(cls) = AnyClass::get(c"QLPreviewPanel") else {
        log::warn!("quick look: no QLPreviewPanel");
        return false;
    };
    hook(mtm);
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    ITEM.set(Some(url));
    let src = source();
    let ours = |panel: *mut AnyObject| -> bool {
        let current: *mut AnyObject = unsafe { msg_send![panel, dataSource] };
        std::ptr::eq(current.cast_const(), Retained::as_ptr(&src).cast())
    };
    let shown = objc2::exception::catch(std::panic::AssertUnwindSafe(|| unsafe {
        let panel: *mut AnyObject = msg_send![cls, sharedPreviewPanel];
        if panel.is_null() {
            return false;
        }
        let visible: bool = msg_send![panel, isVisible];
        if visible && ours(panel) {
            let _: () = msg_send![panel, reloadData];
            return true;
        }
        // Opening it asks the responder chain for a controller: ours (hook),
        // whose beginPreviewPanelControl: hands it the items.
        let _: () = msg_send![panel, makeKeyAndOrderFront: std::ptr::null::<AnyObject>()];
        if ours(panel) {
            return true;
        }
        let _: () = msg_send![panel, orderOut: std::ptr::null::<AnyObject>()];
        false
    }));
    match shown {
        Ok(true) => true,
        Ok(false) => {
            log::warn!("quick look: the panel took no items from us");
            false
        }
        Err(e) => {
            log::warn!("quick look: {e:?}");
            false
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    #[test]
    fn the_preview_panel_class_is_linked() {
        assert!(objc2::runtime::AnyClass::get(c"QLPreviewPanel").is_some());
    }
}
