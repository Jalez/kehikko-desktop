//! Tauri's NSApplication made one CEF accepts.
//!
//! Tauri's windowing (tao) registers its own NSApplication subclass, `TaoApp`, at run time and makes it the
//! application. CEF on macOS expects the application to implement Chromium's `CrAppProtocol` /
//! `CrAppControlProtocol` / `CefAppProtocol`: answer `isHandlingSendEvent`, take `setHandlingSendEvent:`, and be
//! "handling" while `sendEvent:` runs. cefsimple does that with its own subclass; a Tauri app cannot replace tao's,
//! so this adds the methods and the protocols to `TaoApp` itself and wraps tao's `sendEvent:`.

use objc2::ffi;
use objc2::runtime::{AnyClass, AnyObject, AnyProtocol, Bool, Imp, Sel};
use objc2::sel;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

static HANDLING: AtomicBool = AtomicBool::new(false);
static TAO_SEND_EVENT: OnceLock<usize> = OnceLock::new();

unsafe extern "C-unwind" fn is_handling_send_event(_this: &AnyObject, _cmd: Sel) -> Bool {
    Bool::new(HANDLING.load(Ordering::Relaxed))
}

unsafe extern "C-unwind" fn set_handling_send_event(_this: &AnyObject, _cmd: Sel, handling: Bool) {
    HANDLING.store(handling.as_bool(), Ordering::Relaxed);
}

/// tao's `sendEvent:`, called inside "handling", as CEF's `CefScopedSendingEvent` does.
unsafe extern "C-unwind" fn send_event(this: &AnyObject, cmd: Sel, event: *mut AnyObject) {
    let was = HANDLING.swap(true, Ordering::Relaxed);
    if let Some(&imp) = TAO_SEND_EVENT.get() {
        let tao: unsafe extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) = unsafe { std::mem::transmute(imp) };
        unsafe { tao(this, cmd, event) };
    }
    HANDLING.store(was, Ordering::Relaxed);
}

/// What was done, for the results.
pub fn patch() -> serde_json::Value {
    let Some(class) = AnyClass::get(c"TaoApp") else {
        return serde_json::json!({ "taoApp": false });
    };
    let cls = class as *const AnyClass as *mut AnyClass;
    unsafe {
        let a = ffi::class_addMethod(
            cls,
            sel!(isHandlingSendEvent),
            std::mem::transmute::<unsafe extern "C-unwind" fn(&AnyObject, Sel) -> Bool, Imp>(is_handling_send_event),
            c"B@:".as_ptr(),
        );
        let b = ffi::class_addMethod(
            cls,
            sel!(setHandlingSendEvent:),
            std::mem::transmute::<unsafe extern "C-unwind" fn(&AnyObject, Sel, Bool), Imp>(set_handling_send_event),
            c"v@:B".as_ptr(),
        );
        let method = ffi::class_getInstanceMethod(cls, sel!(sendEvent:));
        let old = ffi::method_setImplementation(
            method,
            std::mem::transmute::<unsafe extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject), Imp>(send_event),
        );
        if let Some(old) = old {
            let _ = TAO_SEND_EVENT.set(old as usize);
        }
        let mut protocols = serde_json::Map::new();
        for name in [c"CrAppProtocol", c"CrAppControlProtocol", c"CefAppProtocol"] {
            let found = AnyProtocol::get(name);
            let added = found.map(|p| ffi::class_addProtocol(cls, p as *const AnyProtocol).as_bool());
            protocols.insert(name.to_string_lossy().into_owned(), serde_json::json!(added));
        }
        serde_json::json!({
            "taoApp": true,
            "addedIsHandling": a.as_bool(),
            "addedSetHandling": b.as_bool(),
            "wrappedSendEvent": old.is_some(),
            // null: the protocol is not registered in this process (CEF not loaded yet, or named otherwise).
            "protocols": protocols,
        })
    }
}
