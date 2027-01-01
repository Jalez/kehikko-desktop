//! What each frame Chromium hands over looks like at one point, when it came, and (once) the whole of it.
//!
//! Called from the render handler on the browser's UI thread, which is this program's main thread.

use objc2_io_surface::{IOSurfaceLockOptions, IOSurfaceRef};
use std::cell::{Cell, RefCell};
use std::time::Instant;

thread_local! {
    /// Each frame: when it came, the colour at the probe point, and whether it came as a shared texture.
    pub static LOG: RefCell<Vec<(Instant, [u8; 3], bool)>> = const { RefCell::new(Vec::new()) };
    /// The probe point in CSS pixels.
    pub static PROBE: Cell<(f32, f32)> = const { Cell::new((500.0, 350.0)) };
    pub static SCALE: Cell<f32> = const { Cell::new(1.0) };
    /// Set to have the next frame copied whole into `DUMPED`.
    pub static DUMP: Cell<bool> = const { Cell::new(false) };
    /// Width, height (device pixels) and the BGRA bytes of the copied frame.
    pub static DUMPED: RefCell<Option<(usize, usize, Vec<u8>)>> = const { RefCell::new(None) };
    /// The size of the last frame, in device pixels.
    pub static SIZE: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
}

/// A frame shared as an IOSurface: read the probe pixel (and the whole frame when asked) under a read lock.
pub fn on_surface(handle: *mut std::ffi::c_void) {
    let Some(ptr) = std::ptr::NonNull::new(handle.cast::<IOSurfaceRef>()) else { return };
    // SAFETY: CEF keeps the surface valid for the duration of the paint callback.
    let surface = unsafe { ptr.as_ref() };
    let mut seed = 0u32;
    if unsafe { surface.lock(IOSurfaceLockOptions::ReadOnly, &mut seed) } != 0 {
        return;
    }
    let (w, h, stride) = (surface.width(), surface.height(), surface.bytes_per_row());
    let base = surface.base_address().as_ptr() as *const u8;
    // SAFETY: locked, and the base address covers `stride * h` bytes.
    let bytes = unsafe { std::slice::from_raw_parts(base, stride * h) };
    record(bytes, w, h, stride, true);
    unsafe { surface.unlock(IOSurfaceLockOptions::ReadOnly, &mut seed) };
}

/// A frame in memory (no shared texture: CEF fell back to software).
pub fn on_buffer(buffer: *const u8, w: usize, h: usize) {
    if buffer.is_null() {
        return;
    }
    let bytes = unsafe { std::slice::from_raw_parts(buffer, w * h * 4) };
    record(bytes, w, h, w * 4, false);
}

fn record(bytes: &[u8], w: usize, h: usize, stride: usize, shared: bool) {
    let scale = SCALE.get();
    let (px, py) = PROBE.get();
    let x = ((px * scale) as usize).min(w.saturating_sub(1));
    let y = ((py * scale) as usize).min(h.saturating_sub(1));
    let i = y * stride + x * 4;
    let rgb = if i + 2 < bytes.len() { [bytes[i + 2], bytes[i + 1], bytes[i]] } else { [0, 0, 0] };
    LOG.with_borrow_mut(|log| log.push((Instant::now(), rgb, shared)));
    SIZE.set((w, h));
    if DUMP.get() {
        DUMP.set(false);
        let mut out = Vec::with_capacity(w * h * 4);
        for row in 0..h {
            out.extend_from_slice(&bytes[row * stride..row * stride + w * 4]);
        }
        DUMPED.set(Some((w, h, out)));
    }
}
