//! CI only. Timestamp input dispatch and actual changes in the texture's
//! top-left marker on the same monotonic clock. Never log page or key data.
use objc2_io_surface::{IOSurfaceLockOptions, IOSurfaceRef};
use std::sync::OnceLock;
use std::time::Instant;

fn stamp() -> u128 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_micros()
}

pub fn input(text: &str) {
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
