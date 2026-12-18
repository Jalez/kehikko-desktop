use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{msg_send, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSAutoresizingMaskOptions, NSView, NSWindowOrderingMode};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_io_surface::{IOSurfaceLockOptions, IOSurfaceRef};
use objc2_quartz_core::{kCAGravityResize, CALayer, CATransaction};

thread_local! {
    pub(super) static HOST: std::cell::OnceCell<Retained<NSView>> = const { std::cell::OnceCell::new() };
}

pub unsafe fn install(wk: &NSView) {
    let mtm = MainThreadMarker::new().unwrap();
    super::drag::install(wk);
    let key = objc2_foundation::NSString::from_str("drawsBackground");
    let no: Retained<AnyObject> = msg_send![objc2::class!(NSNumber), numberWithBool: false];
    let _: () = msg_send![wk, setValue: &*no, forKey: &*key];
    let parent: Retained<NSView> = unsafe { msg_send![wk, superview] };
    let bounds = parent.bounds();

    let host = NSView::initWithFrame(NSView::alloc(mtm), bounds);
    host.setWantsLayer(true);
    host.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );

    parent.addSubview_positioned_relativeTo(&host, NSWindowOrderingMode::Below, Some(wk));
    HOST.with(|v| {
        let _ = v.set(host);
    });
}

pub fn create() -> Option<Retained<CALayer>> {
    let host = HOST.with(|v| v.get().cloned())?;
    let host_layer: Retained<CALayer> = unsafe { msg_send![&host, layer] };
    let layer = CALayer::new();
    layer.setAnchorPoint(CGPoint { x: 0.0, y: 0.0 });
    layer.setHidden(true);
    layer.setContentsGravity(unsafe { kCAGravityResize });
    host_layer.addSublayer(&layer);
    Some(layer)
}

pub fn present(layer: &CALayer, surface: *mut std::ffi::c_void) {
    if surface.is_null() {
        return;
    }
    let object = unsafe { &*(surface as *const AnyObject) };
    CATransaction::begin();
    CATransaction::setDisableActions(true);
    let same = unsafe { layer.contents() }.is_some_and(|c| std::ptr::eq(&*c, object));
    unsafe { layer.setContents(Some(object)) };
    if same {
        let _: () = unsafe { msg_send![layer, setContentsChanged] };
    }
    CATransaction::commit();
}

pub fn place(layer: &CALayer, [x, y, w, h]: [f64; 4], hidden: bool) {
    let height = HOST.with(|v| v.get().unwrap().bounds().size.height);
    CATransaction::begin();
    CATransaction::setDisableActions(true);
    layer.setFrame(CGRect {
        origin: CGPoint {
            x,
            y: height - y - h,
        },
        size: CGSize {
            width: w,
            height: h,
        },
    });
    layer.setHidden(hidden);
    CATransaction::commit();
}

pub fn snapshot(layer: &CALayer) -> Option<Vec<u8>> {
    let contents = unsafe { layer.contents() }?;
    let surface = unsafe { &*(Retained::as_ptr(&contents) as *const IOSurfaceRef) };
    let (w, h, stride) = (surface.width(), surface.height(), surface.bytes_per_row());
    // CEF paints packed BGRA. Do not construct a slice for a planar,
    // oversized or padded surface whose last row runs beyond its allocation.
    let len = stride.checked_mul(h)?;
    if w == 0
        || h == 0
        || w > 8192
        || h > 8192
        || surface.bytes_per_element() != 4
        || stride < w * 4
        || len > surface.alloc_size()
    {
        return None;
    }
    let mut out = Vec::with_capacity(54 + w * h * 4);
    let mut seed = 0u32;
    if unsafe { surface.lock(IOSurfaceLockOptions::ReadOnly, &mut seed) } != 0 {
        return None;
    }
    let base = surface.base_address().as_ptr() as *const u8;
    let bytes = unsafe { std::slice::from_raw_parts(base, len) };
    let size = 54 + w * h * 4;

    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(size as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&(-(h as i32)).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&[0u8; 24]);
    for row in 0..h {
        out.extend_from_slice(&bytes[row * stride..row * stride + w * 4]);
    }
    unsafe { surface.unlock(IOSurfaceLockOptions::ReadOnly, &mut seed) };
    Some(out)
}

use objc2::{define_class, sel, DefinedClass};
use objc2_app_kit::{NSMenu, NSMenuItem};
use objc2_foundation::{NSObject, NSString};
define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = std::cell::Cell<Option<i32>>]
    struct NativeMenuTarget;

    impl NativeMenuTarget {
        #[unsafe(method(choose:))]
        fn choose(&self,item:&NSMenuItem){
            self.ivars().set(Some(item.tag() as i32));
        }
    }
);

pub fn menu(id: &str, x: i32, y: i32, items: Vec<(i32, String, bool)>) -> Option<i32> {
    let frame = super::VIEWS.with_borrow(|views| Some(views.get(id)?.layer.frame()))?;
    let host = HOST.with(|v| v.get().cloned())?;
    let mtm = MainThreadMarker::new()?;
    let target = NativeMenuTarget::alloc(mtm).set_ivars(Default::default());
    let target: Retained<NativeMenuTarget> = unsafe { msg_send![super(target), init] };
    let menu = NSMenu::new(mtm);
    menu.setAutoenablesItems(false);
    for (command, label, enabled) in items {
        if label.is_empty() {
            menu.addItem(&NSMenuItem::separatorItem(mtm));
            continue;
        }
        let item = NSMenuItem::new(mtm);
        item.setTitle(&NSString::from_str(&label));
        item.setEnabled(enabled && command >= 0);
        item.setTag(command as isize);
        unsafe {
            item.setTarget(Some(&target));
            item.setAction(Some(sel!(choose:)));
        }
        menu.addItem(&item);
    }
    let at = CGPoint {
        x: frame.origin.x + x as f64,
        y: frame.origin.y + frame.size.height - y as f64,
    };
    menu.popUpMenuPositioningItem_atLocation_inView(None, at, Some(&host));
    target.ivars().get()
}
