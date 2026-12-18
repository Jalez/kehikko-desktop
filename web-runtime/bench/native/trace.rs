//! CI only. Timestamp input dispatch and actual changes in the texture's
//! top-left marker on the same monotonic clock. Never log page or key data.
use objc2_io_surface::{IOSurfaceLockOptions, IOSurfaceRef};
use std::sync::OnceLock;
use std::time::Instant;

pub fn stamp() -> u128 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_micros()
}

// All three hooks run on the UI thread. Batch between wheels so the
// pump never formats or writes output. The last wheel closes the interval.
thread_local! {
    // Leave idle measurement alone and avoid flushing startup events.
    static ACTIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static EVENTS: std::cell::RefCell<Vec<(u128, &'static str)>> = const {
        std::cell::RefCell::new(Vec::new())
    };
}

pub fn event(kind: &'static str) {
    if !ACTIVE.get() {
        return;
    }
    EVENTS.with_borrow_mut(|events| {
        if events.len() < 4096 {
            events.push((stamp(), kind));
        } else if events.len() == 4096 {
            events.push((stamp(), "overflow"));
        }
    });
}

pub fn input(text: &str, received: u128) {
    let Ok(command) = serde_json::from_str::<serde_json::Value>(text) else {
        return;
    };
    let label = match command["params"]["type"].as_str() {
        Some("mousePressed") => "click",
        Some("keyDown") => "key",
        Some("mouseWheel") => "wheel",
        _ => return,
    };
    println!("native-trace {} {}", stamp(), label);
    if label == "wheel" {
        ACTIVE.set(true);
        EVENTS.with_borrow_mut(|events| events.push((received, "received")));
    }
}

pub fn flush() {
    EVENTS.with_borrow_mut(|events| {
        println!("native-events {}", serde_json::to_string(events).unwrap());
        events.clear();
    });
}

pub fn frame(ptr: *mut std::ffi::c_void) {
    let Some(surface) = (unsafe { ptr.cast::<IOSurfaceRef>().as_ref() }) else {
        return;
    };
    let mut seed = 0;
    if surface.alloc_size() < 4
        || unsafe { surface.lock(IOSurfaceLockOptions::ReadOnly, &mut seed) } != 0
    {
        return;
    }
    let pixel = unsafe {
        surface
            .base_address()
            .cast::<u32>()
            .as_ptr()
            .read_unaligned()
    };
    unsafe { surface.unlock(IOSurfaceLockOptions::ReadOnly, &mut seed) };
    println!("native-trace {} frame {}", stamp(), pixel);
}
