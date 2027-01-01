//! The texture's layer under the webview, what the page says to it, the snapshot, and window captures.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly, msg_send};
use objc2_app_kit::{NSAutoresizingMaskOptions, NSColor, NSView, NSWindow, NSWindowOrderingMode};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_io_surface::{IOSurfaceLockOptions, IOSurfaceRef};
use objc2_quartz_core::{CALayer, CATransaction, kCAGravityResize};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Instant;
use tao::platform::macos::WindowExtMacOS;
use wry::WebViewExtMacOS;

thread_local! {
    static LAYER: RefCell<Option<Retained<CALayer>>> = const { RefCell::new(None) };
    static HEIGHT: Cell<f64> = const { Cell::new(700.0) };
    static FROZEN: Cell<bool> = const { Cell::new(false) };
    static HOLE: Cell<(f64, f64, f64, f64)> = const { Cell::new((0.0, 0.0, 0.0, 0.0)) };
}

pub static DONE: AtomicBool = AtomicBool::new(false);
pub static STATS: Mutex<Option<Value>> = Mutex::new(None);
static MARKS: Mutex<Vec<(&'static str, Instant)>> = Mutex::new(Vec::new());
static ALL_MARKS: Mutex<Vec<(String, Instant)>> = Mutex::new(Vec::new());
static CURRENT: Mutex<&'static str> = Mutex::new("start");
pub static PRESENTED: Mutex<Vec<Instant>> = Mutex::new(Vec::new());
pub static HOLES: Mutex<Vec<Instant>> = Mutex::new(Vec::new());
pub static SNAP_MS: Mutex<Vec<f64>> = Mutex::new(Vec::new());
pub static CAPTURES: Mutex<Vec<Value>> = Mutex::new(Vec::new());

/// A layer-backed view under the webview, in the same window, holding the texture's layer.
pub fn install(window: &tao::window::Window, webview: &wry::WebView) {
    let mtm = MainThreadMarker::new().expect("main thread");
    let ns_window: &NSWindow = unsafe { &*(window.ns_window() as *const NSWindow) };
    ns_window.setBackgroundColor(Some(&NSColor::blackColor()));
    let wk = webview.webview();
    let parent: Retained<NSView> = unsafe { msg_send![&*wk, superview] };
    let bounds = parent.bounds();
    HEIGHT.set(bounds.size.height);
    let host = NSView::initWithFrame(NSView::alloc(mtm), bounds);
    host.setWantsLayer(true);
    host.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
    let wk_view: &NSView = &wk;
    parent.addSubview_positioned_relativeTo(&host, NSWindowOrderingMode::Below, Some(wk_view));
    let host_layer: Retained<CALayer> = unsafe { msg_send![&host, layer] };
    let layer = CALayer::new();
    layer.setAnchorPoint(CGPoint { x: 0.0, y: 0.0 });
    layer.setHidden(true);
    layer.setContentsGravity(unsafe { kCAGravityResize });
    host_layer.addSublayer(&layer);
    LAYER.set(Some(layer));

    if let Ok(dir) = std::env::var("C3_CAPTURES") {
        let number = ns_window.windowNumber();
        std::thread::spawn(move || captures(dir, number));
    }
}

/// A new frame from Chromium: the layer shows that IOSurface. Chromium reuses a surface only once nothing shows it.
pub fn present(surface: *mut std::ffi::c_void) {
    if surface.is_null() {
        return;
    }
    LAYER.with_borrow(|layer| {
        let Some(layer) = layer else { return };
        let object = unsafe { &*(surface as *const AnyObject) };
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        let same = unsafe { layer.contents() }.is_some_and(|c| std::ptr::eq(&*c, object));
        unsafe { layer.setContents(Some(object)) };
        if same {
            let _: () = unsafe { msg_send![&**layer, setContentsChanged] };
        }
        CATransaction::commit();
    });
    PRESENTED.lock().unwrap().push(Instant::now());
}

/// Where the hole is (CSS pixels from the top left); the layer goes there in one transaction, without animation.
fn place(x: f64, y: f64, w: f64, h: f64) {
    LAYER.with_borrow(|layer| {
        let Some(layer) = layer else { return };
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        layer.setFrame(CGRect { origin: CGPoint { x, y: HEIGHT.get() - y - h }, size: CGSize { width: w, height: h } });
        layer.setHidden(h < 1.0 || FROZEN.get());
        CATransaction::commit();
    });
}

/// What the page posts: the hole, whether a snapshot stands in it, the timeline's marks, and its end.
pub fn on_page_message(body: &str) {
    let Ok(m) = serde_json::from_str::<Value>(body) else { return };
    if let Some(f) = m.get("frozen").and_then(Value::as_bool) {
        FROZEN.set(f);
    }
    if let Some(h) = m.get("hole") {
        let n = |k: &str| h.get(k).and_then(Value::as_f64).unwrap_or(0.0);
        HOLE.set((n("x"), n("y"), n("w"), n("h")));
        HOLES.lock().unwrap().push(Instant::now());
        place(n("x"), n("y"), n("w"), n("h"));
    }
    if let Some(mark) = m.get("mark").and_then(Value::as_str) {
        let name: &'static str = match mark {
            "still" => "still",
            "move-start" => "move-start",
            "move-end" => "move-end",
            "settled" => "settled",
            "fold" => "fold",
            "unfold" => "unfold",
            _ => "end",
        };
        let now = Instant::now();
        MARKS.lock().unwrap().push((name, now));
        ALL_MARKS.lock().unwrap().push((name.to_string(), now));
        *CURRENT.lock().unwrap() = name;
    }
    if let Some(stats) = m.get("done") {
        *STATS.lock().unwrap() = Some(stats.clone());
        DONE.store(true, Ordering::Relaxed);
    }
}

/// Marks not yet taken by the main loop (which reads the processor at each).
pub fn take_marks() -> Vec<(&'static str, Instant)> {
    std::mem::take(&mut *MARKS.lock().unwrap())
}

pub fn all_marks() -> Vec<(String, Instant)> {
    ALL_MARKS.lock().unwrap().clone()
}

/// The frame the layer shows, as a top-down 32-bit BMP: what the page puts in the hole while it moves.
/// Called by the webview's `c3:` scheme handler, on the main thread.
pub fn snapshot() -> Vec<u8> {
    let started = Instant::now();
    let bmp = LAYER.with_borrow(|layer| {
        let layer = layer.as_ref()?;
        let contents = unsafe { layer.contents() }?;
        let surface = unsafe { &*(Retained::as_ptr(&contents) as *const IOSurfaceRef) };
        let mut seed = 0u32;
        if unsafe { surface.lock(IOSurfaceLockOptions::ReadOnly, &mut seed) } != 0 {
            return None;
        }
        let (w, h, stride) = (surface.width(), surface.height(), surface.bytes_per_row());
        let base = surface.base_address().as_ptr() as *const u8;
        let bytes = unsafe { std::slice::from_raw_parts(base, stride * h) };
        let size = 54 + w * h * 4;
        let mut out = Vec::with_capacity(size);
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
    });
    SNAP_MS.lock().unwrap().push(started.elapsed().as_secs_f64() * 1000.0);
    bmp.unwrap_or_default()
}

/// Window captures, one after another on their own thread so the main thread never waits for one, each labelled
/// with the timeline's mark when it began and when it ended (a capture spanning two is not counted).
fn captures(dir: String, number: isize) {
    let started = Instant::now();
    let mut n = 0;
    while !DONE.load(Ordering::Relaxed) && started.elapsed().as_secs() < 30 {
        let path = format!("{dir}/capture-{n}.png");
        let before = *CURRENT.lock().unwrap();
        let t0 = started.elapsed().as_secs_f64() * 1000.0;
        let ok = std::process::Command::new("/usr/sbin/screencapture")
            .args(["-x", "-o", "-l", &number.to_string(), &path])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        let after = *CURRENT.lock().unwrap();
        let t1 = started.elapsed().as_secs_f64() * 1000.0;
        CAPTURES.lock().unwrap().push(json!({ "n": n, "file": format!("capture-{n}.png"), "ok": ok, "markBefore": before, "markAfter": after, "startMs": t0, "endMs": t1 }));
        n += 1;
        std::thread::sleep(std::time::Duration::from_millis(60));
    }
}
