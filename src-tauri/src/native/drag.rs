//! Leave WebKit's HTML drop path intact outside visible surfaces. File paths
//! come from AppKit's drag pasteboard, never from a web command.
use super::{layer::HOST, VIEWS};
use cef::*;
use objc2::AnyThread;
use objc2::{
    define_class, ffi, msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject, Bool, Imp, ProtocolObject, Sel},
    sel, DefinedClass, MainThreadMarker, MainThreadOnly,
};
use objc2_app_kit::*;
use objc2_foundation::{
    NSArray, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, NSURL,
};
use std::sync::OnceLock;

type Perform =
    unsafe extern "C-unwind" fn(&AnyObject, Sel, &ProtocolObject<dyn NSDraggingInfo>) -> Bool;
static ORIGINAL: OnceLock<Perform> = OnceLock::new();

// Override only on wry's view class, even if it inherited the implementation.
pub unsafe fn install(wk: &NSView) {
    let cls = wk.class() as *const AnyClass as *mut AnyClass;
    let selector = sel!(performDragOperation:);
    let method = ffi::class_getInstanceMethod(cls, selector);
    if method.is_null() || ORIGINAL.get().is_some() {
        return;
    }
    let Some(old) = ffi::method_getImplementation(method) else {
        return;
    };
    let _ = ORIGINAL.set(std::mem::transmute::<Imp, Perform>(old));
    let new = std::mem::transmute::<Perform, Imp>(perform);
    if !ffi::class_addMethod(cls, selector, new, ffi::method_getTypeEncoding(method)).as_bool() {
        ffi::method_setImplementation(method, new);
    }
}

unsafe extern "C-unwind" fn perform(
    view: &AnyObject,
    cmd: Sel,
    info: &ProtocolObject<dyn NSDraggingInfo>,
) -> Bool {
    if receive(info).is_some() {
        Bool::YES
    } else {
        ORIGINAL.get().unwrap()(view, cmd, info)
    }
}

fn receive(info: &ProtocolObject<dyn NSDraggingInfo>) -> Option<()> {
    let view = HOST.with(|v| v.get().cloned())?;
    let at = view.convertPoint_fromView(info.draggingLocation(), None);
    let (host, event) = VIEWS.with_borrow(|views| {
        views.values().find_map(|v| {
            let f = v.layer.frame();
            let x = at.x - f.origin.x;
            let y = f.origin.y + f.size.height - at.y;
            if v.layer.isHidden() || x < 0. || y < 0. || x >= f.size.width || y >= f.size.height {
                return None;
            }
            Some((
                v.browser.host()?,
                MouseEvent {
                    x: x as i32,
                    y: y as i32,
                    ..Default::default()
                },
            ))
        })
    })?;
    let items = info.draggingPasteboard().pasteboardItems()?;
    let mut data = drag_data_create()?;
    let mut files = 0;
    for i in 0..items.count() {
        let item = items.objectAtIndex(i);
        let Some(value) = item.stringForType(unsafe { NSPasteboardTypeFileURL }) else {
            continue;
        };
        let Some(url) = NSURL::URLWithString(&value) else {
            continue;
        };
        if !url.isFileURL() {
            continue;
        }
        let Some(path) = url.path() else { continue };
        data.add_file(Some(&path.to_string().as_str().into()), None);
        files += 1;
    }
    if files == 0 {
        return None;
    }
    let copy = sys::cef_drag_operations_mask_t::DRAG_OPERATION_COPY.into();
    host.drag_target_drag_enter(Some(&mut data), Some(&event), copy);
    host.drag_target_drag_over(Some(&event), copy);
    host.drag_target_drop(Some(&event));
    Some(())
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = String]
    struct WebDragSource;
    unsafe impl NSObjectProtocol for WebDragSource {}
    unsafe impl NSDraggingSource for WebDragSource {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn draggingSession_sourceOperationMaskForDraggingContext(
            &self,
            _session: &NSDraggingSession,
            _context: NSDraggingContext,
        ) -> NSDragOperation {
            NSDragOperation::Copy
        }
        #[unsafe(method(draggingSession:endedAtPoint:operation:))]
        fn draggingSession_endedAtPoint_operation(
            &self,
            _session: &NSDraggingSession,
            point: NSPoint,
            operation: NSDragOperation,
        ) {
            let view = HOST.with(|v| v.get().cloned()).unwrap();
            let Some(window) = view.window() else { return };
            let at = view.convertPoint_fromView(window.convertPointFromScreen(point), None);
            if let Some((host, frame)) = VIEWS.with_borrow(|views| {
                let v = views.get(self.ivars())?;
                Some((v.browser.host()?, v.layer.frame()))
            }) {
                let op = if operation.contains(NSDragOperation::Copy) {
                    sys::cef_drag_operations_mask_t::DRAG_OPERATION_COPY.into()
                } else {
                    DragOperationsMask::default()
                };
                host.drag_source_ended_at(
                    (at.x - frame.origin.x) as i32,
                    (frame.origin.y + frame.size.height - at.y) as i32,
                    op,
                );
                host.drag_source_system_drag_ended();
            }
        }
    }
);

pub fn begin(id: &str, data: &DragData, ops: DragOperationsMask, x: i32, y: i32) -> Option<()> {
    if ops.as_ref().0 & 1 == 0 {
        return None;
    }
    let text = if data.is_link() != 0 {
        CefString::from(&data.link_url())
    } else {
        CefString::from(&data.fragment_text())
    }
    .to_string();
    if text.is_empty() {
        return None;
    }
    let mtm = MainThreadMarker::new()?;
    let view = HOST.with(|v| v.get().cloned())?;
    let event = view.window()?.currentEvent()?;
    let frame = VIEWS.with_borrow(|views| Some(views.get(id)?.layer.frame()))?;
    let source = WebDragSource::alloc(mtm).set_ivars(id.to_owned());
    let source: Retained<WebDragSource> = unsafe { msg_send![super(source), init] };
    let string = NSString::from_str(&text);
    let item = NSDraggingItem::initWithPasteboardWriter(
        NSDraggingItem::alloc(),
        ProtocolObject::from_ref(&*string),
    );
    let at = NSPoint {
        x: frame.origin.x + x as f64,
        y: frame.origin.y + frame.size.height - y as f64,
    };
    let image = NSImage::imageNamed(&NSString::from_str("NSMultipleDocuments"))?;
    unsafe {
        item.setDraggingFrame_contents(
            NSRect {
                origin: at,
                size: NSSize {
                    width: 24.,
                    height: 24.,
                },
            },
            Some(&image),
        );
    }
    view.beginDraggingSessionWithItems_event_source(
        &NSArray::from_retained_slice(&[item]),
        &event,
        ProtocolObject::from_ref(&*source),
    );
    Some(())
}
