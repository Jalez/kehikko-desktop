//! CEF's handlers: the application (command line, the scheduled pump), the browser's view and its frames.

use crate::Wake;
use cef::{rc::Rc, *};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tao::event_loop::EventLoopProxy;

pub static READY: AtomicBool = AtomicBool::new(false);
static PROXY: OnceLock<Mutex<EventLoopProxy<Wake>>> = OnceLock::new();
/// When CEF asked to be given work next.
static SCHEDULED: Mutex<Option<Instant>> = Mutex::new(None);
/// At most this long between turns of CEF's work, as cefclient's external pump (`kMaxTimerDelay`, 1/30 s).
const MAX_DELAY: Duration = Duration::from_millis(33);

pub fn set_proxy(proxy: EventLoopProxy<Wake>) {
    let _ = PROXY.set(Mutex::new(proxy));
}

/// Is CEF's work due? Taking it clears the schedule; CEF sets a new one while it works.
pub fn due(now: Instant) -> bool {
    let mut s = SCHEDULED.lock().unwrap();
    match *s {
        Some(at) if at <= now => {
            *s = None;
            true
        }
        _ => false,
    }
}

/// After a turn of work with nothing scheduled, come back within `MAX_DELAY` anyway.
pub fn after_work(now: Instant) {
    let mut s = SCHEDULED.lock().unwrap();
    if s.is_none() {
        *s = Some(now + MAX_DELAY);
    }
}

pub fn next_due() -> Instant {
    SCHEDULED.lock().unwrap().unwrap_or_else(|| Instant::now() + MAX_DELAY)
}

fn schedule(delay_ms: i64) {
    let at = Instant::now() + Duration::from_millis(delay_ms.clamp(0, MAX_DELAY.as_millis() as i64) as u64);
    {
        let mut s = SCHEDULED.lock().unwrap();
        *s = Some(s.map_or(at, |old| old.min(at)));
    }
    if let Some(proxy) = PROXY.get() {
        let _ = proxy.lock().unwrap().send_event(Wake::Pump);
    }
}

#[derive(Clone)]
pub struct C3App;

wrap_app! {
    pub struct AppBuilder {
        app: C3App,
    }

    impl App {
        fn on_before_command_line_processing(&self, _process_type: Option<&CefStringUtf16>, command_line: Option<&mut CommandLine>) {
            let Some(command_line) = command_line else { return };
            command_line.append_switch(Some(&"no-startup-window".into()));
            command_line.append_switch(Some(&"noerrdialogs".into()));
            command_line.append_switch(Some(&"hide-crash-restore-bubble".into()));
            command_line.append_switch(Some(&"use-mock-keychain".into()));
            command_line.append_switch_with_value(Some(&"force-color-profile".into()), Some(&"srgb".into()));
        }

        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
            Some(ProcessBuilder::new(C3Process))
        }
    }
}

pub fn app() -> App {
    AppBuilder::new(C3App)
}

#[derive(Clone)]
pub struct C3Process;

wrap_browser_process_handler! {
    pub struct ProcessBuilder {
        handler: C3Process,
    }

    impl BrowserProcessHandler {
        fn on_context_initialized(&self) {
            READY.store(true, Ordering::Relaxed);
        }

        /// CEF says when it next needs the UI thread: the loop sleeps until then.
        fn on_schedule_message_pump_work(&self, delay_ms: i64) {
            schedule(delay_ms);
        }
    }
}

#[derive(Clone)]
pub struct C3Render {
    size: (i32, i32),
    scale: f32,
}

wrap_render_handler! {
    pub struct RenderBuilder {
        handler: C3Render,
    }

    impl RenderHandler {
        fn view_rect(&self, _browser: Option<&mut Browser>, rect: Option<&mut Rect>) {
            if let Some(rect) = rect {
                rect.width = self.handler.size.0;
                rect.height = self.handler.size.1;
            }
        }

        fn screen_info(&self, _browser: Option<&mut Browser>, screen_info: Option<&mut ScreenInfo>) -> ::std::os::raw::c_int {
            if let Some(screen_info) = screen_info {
                screen_info.device_scale_factor = self.handler.scale;
                return 1;
            }
            0
        }

        fn on_accelerated_paint(&self, _browser: Option<&mut Browser>, type_: PaintElementType, _dirty_rects: Option<&[Rect]>, info: Option<&AcceleratedPaintInfo>) {
            let Some(info) = info else { return };
            if type_ == PaintElementType::default() {
                crate::probe::on_surface(info.shared_texture_io_surface);
                crate::layer::present(info.shared_texture_io_surface);
            }
        }

        fn on_paint(&self, _browser: Option<&mut Browser>, _type_: PaintElementType, _dirty_rects: Option<&[Rect]>, buffer: *const u8, width: ::std::os::raw::c_int, height: ::std::os::raw::c_int) {
            if !buffer.is_null() && width > 0 && height > 0 {
                crate::probe::on_buffer(buffer, width as usize, height as usize);
            }
        }
    }
}

wrap_client! {
    pub struct ClientBuilder {
        render_handler: RenderHandler,
    }

    impl Client {
        fn render_handler(&self) -> Option<RenderHandler> {
            Some(self.render_handler.clone())
        }
    }
}

/// The off-screen browser: shared textures, CEF's own 60 Hz frame clock (no begin frames sent from here).
pub fn create_browser(size: (i32, i32), scale: f32) -> Option<Browser> {
    let window_info = WindowInfo {
        windowless_rendering_enabled: 1,
        shared_texture_enabled: 1,
        external_begin_frame_enabled: 0,
        ..Default::default()
    };
    let settings = BrowserSettings { windowless_frame_rate: 60, ..Default::default() };
    let mut client = ClientBuilder::new(RenderBuilder::new(C3Render { size, scale }));
    browser_host_create_browser_sync(Some(&window_info), Some(&mut client), Some(&"about:blank".into()), Some(&settings), None, None)
}
