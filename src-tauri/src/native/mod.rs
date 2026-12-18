//! CEF belongs to Tao's UI thread. Only deadlines, bytes and opaque IDs cross threads.
mod devtools;
mod drag;
mod handlers;
mod layer;
#[path = "../../../web-runtime/engine/src/nsapp.rs"]
mod nsapp;
mod scroll;
#[cfg(feature = "native-bench")]
#[path = "../../../web-runtime/bench/native/trace.rs"]
mod trace;

use cef::{args::Args, *};
use kehikot_web_runtime_manifest as manifest;
use objc2::rc::Retained;
use objc2_quartz_core::CALayer;
use serde_json::{json, Value};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    path::PathBuf,
    sync::{atomic::Ordering, Mutex, OnceLock},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager};
use tokio::sync::{oneshot, Notify};

struct Surface {
    scroll: RefCell<scroll::Scroll>,
    browser: Browser,
    layer: Retained<CALayer>,
    size: handlers::Size,
    _observer: Registration,
    connection: tauri::async_runtime::JoinHandle<()>,
}
impl Drop for Surface {
    fn drop(&mut self) {
        self.connection.abort();
        self.layer.removeFromSuperlayer();
        if let Some(host) = self.browser.host() {
            host.close_browser(1);
        }
    }
}
thread_local! {
    static VIEWS:RefCell<HashMap<String,Surface>>=RefCell::default();
    static STARTED:Cell<bool>=const {Cell::new(false)};
}
static INIT: OnceLock<Result<(), String>> = OnceLock::new();
static CHECK: OnceLock<Result<PathBuf, String>> = OnceLock::new();
static DEADLINE: Mutex<Option<Instant>> = Mutex::new(None);
static WAKE: Notify = Notify::const_new();

pub fn install(app: &tauri::App, window: &tauri::WebviewWindow, port: u16) -> tauri::Result<()> {
    app.add_capability(
        tauri::ipc::CapabilityBuilder::new("native-host")
            .local(false)
            .window("main")
            .remote(format!("http://127.0.0.1:{port}"))
            .permission("allow-native"),
    )?;
    #[cfg(feature = "native-bench")]
    unsafe {
        let ns_window = &*window.ns_window()?.cast::<objc2_app_kit::NSWindow>();
        println!("native-window {}", ns_window.windowNumber());
    }
    window.with_webview(|web| unsafe { layer::install(&*web.inner().cast()) })
}

fn check() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let contents = exe
        .parent()
        .and_then(|p| p.parent())
        .ok_or("Missing Contents")?;
    match manifest::check_in_app(contents, manifest::CEF, manifest::this_arch()) {
        manifest::Status::Ready { .. } => Ok(contents.join("Frameworks")),
        other => Err(format!("Web runtime unavailable: {other:?}")),
    }
}

fn schedule(ms: i64) {
    let at = Instant::now() + Duration::from_millis(ms.clamp(0, 33) as u64);
    let mut due = DEADLINE.lock().unwrap();
    if due.map_or(true, |old| at < old) {
        *due = Some(at);
        WAKE.notify_one();
    }
}

async fn ui<T: Send + 'static>(
    app: &AppHandle,
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = oneshot::channel();
    app.run_on_main_thread(move || {
        let _ = tx.send(f());
    })
    .map_err(|e| e.to_string())?;
    rx.await.map_err(|e| e.to_string())?
}

// AppKit sees the input in WebKit. Give the external pump the same
// latency-sensitive interval while the events are reaching Chromium.
// The activity expires even if the viewer disconnects mid-gesture.
use objc2_foundation::{NSActivityOptions, NSObjectProtocol, NSProcessInfo, NSString};
type Activity = Retained<objc2::runtime::ProtocolObject<dyn NSObjectProtocol>>;
thread_local! {
    static INPUT: RefCell<Option<(Instant,Activity)>>=const {RefCell::new(None)};
}
fn interactive() {
    INPUT.with_borrow_mut(|current| {
        let now = Instant::now();
        if let Some((last, _)) = current {
            *last = now;
            return;
        }
        let token = NSProcessInfo::processInfo().beginActivityWithOptions_reason(
            NSActivityOptions::UserInitiatedAllowingIdleSystemSleep
                | NSActivityOptions::LatencyCritical,
            &NSString::from_str("Web view input"),
        );
        *current = Some((now, token));
    });
}
fn end_input(force: bool) {
    INPUT.with_borrow_mut(|current| {
        if force
            || current
                .as_ref()
                .is_some_and(|(last, _)| last.elapsed() > Duration::from_millis(250))
        {
            if let Some((_, token)) = current.take() {
                unsafe { NSProcessInfo::processInfo().endActivity(&token) };
            }
        }
    });
}

fn recover_scroll() {
    if INPUT.with_borrow(Option::is_none) {
        return;
    }
    let now = Instant::now();
    // Invalidation can re-enter the paint handler. Release the views first.
    let updates = VIEWS.with_borrow(|views| {
        views
            .values()
            .filter_map(|view| {
                let mut scroll = view.scroll.borrow_mut();
                let stalled = scroll.take_stall(now) && !view.layer.isHidden();
                let rate = scroll.rate(now, stalled);
                if let Some(ms) = scroll.recovery_pump_ms(now) {
                    schedule(ms);
                }
                if stalled || rate.is_some() {
                    Some((view.browser.host()?, rate, stalled))
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
    });
    for (host, rate, stalled) in updates {
        if let Some(rate) = rate {
            host.set_windowless_frame_rate(rate);
        }
        if stalled {
            host.invalidate(PaintElementType::VIEW);
            schedule(0);
        }
    }
}

async fn pump(app: AppHandle) {
    loop {
        let at = DEADLINE.lock().unwrap().unwrap_or_else(Instant::now);
        // An immediate CEF request is already due. Avoid another tick of
        // the timer wheel on the path from an input event to its frame.
        if at > Instant::now() {
            tokio::select! {
                _=WAKE.notified()=>continue,
                _=tokio::time::sleep_until(at.into())=>{}
            }
        }
        if ui(&app, || {
            if !STARTED.get() {
                return Err("Stopped".into());
            }
            DEADLINE.lock().unwrap().take();
            #[cfg(feature = "native-bench")]
            trace::event("pump");
            do_message_loop_work();
            #[cfg(feature = "native-bench")]
            trace::event("return");
            recover_scroll();
            end_input(false);
            schedule(33);
            Ok(())
        })
        .await
        .is_err()
        {
            break;
        }
    }
}

fn start(handle: AppHandle, runtime: PathBuf) -> Result<(), String> {
    if STARTED.get() {
        return Ok(());
    }
    let cache = handle
        .path()
        .app_cache_dir()
        .map_err(|e| e.to_string())?
        .join("NativeWeb");
    let framework = runtime.join(manifest::FRAMEWORK);
    let library = framework.join("Chromium Embedded Framework");
    let c_path = std::ffi::CString::new(library.to_string_lossy().as_bytes())
        .map_err(|_| "a NUL in the runtime's path")?;
    if load_library(Some(unsafe { &*c_path.as_ptr() })) != 1 {
        return Err(format!("CEF could not load {}", library.display()));
    }

    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);
    if nsapp::patch()["wrappedSendEvent"] != true {
        return Err("Cannot install CEF on TaoApp".into());
    }
    let helper = runtime.join(format!(
        "{}.app/Contents/MacOS/{}",
        manifest::HELPER,
        manifest::HELPER
    ));
    let settings = Settings {
        windowless_rendering_enabled: 1,
        external_message_pump: 1,
        no_sandbox: 0,
        framework_dir_path: framework.to_string_lossy().as_ref().into(),
        browser_subprocess_path: helper.to_string_lossy().as_ref().into(),
        root_cache_path: cache.to_string_lossy().as_ref().into(),
        ..Default::default()
    };

    let args = Args::new();
    let mut app = handlers::app();
    if initialize(
        Some(args.as_main_args()),
        Some(&settings),
        Some(&mut app),
        std::ptr::null_mut(),
    ) != 1
    {
        return Err("CEF did not start (initialize returned 0)".into());
    }

    STARTED.set(true);
    schedule(0);
    tauri::async_runtime::spawn(pump(handle));
    Ok(())
}

pub fn stop() {
    end_input(true);
    if !STARTED.replace(false) {
        return;
    }
    clear();
    let end = Instant::now() + Duration::from_secs(3);
    while handlers::LIVE.load(Ordering::Relaxed) > 0 && Instant::now() < end {
        do_message_loop_work();
        std::thread::sleep(Duration::from_millis(2));
    }
    if handlers::LIVE.load(Ordering::Relaxed) == 0 {
        shutdown();
    }
}

pub fn clear() {
    let old = VIEWS.take();
    drop(old);
}

fn present(id: &str, ptr: *mut std::ffi::c_void) {
    VIEWS.with_borrow(|views| {
        if let Some(view) = views.get(id) {
            #[cfg(feature = "native-bench")]
            trace::frame(ptr);
            view.scroll.borrow_mut().painted(Instant::now());
            layer::present(&view.layer, ptr)
        }
    });
}

#[tauri::command]
pub async fn native_open(window: tauri::WebviewWindow) -> Result<Value, String> {
    let app = window.app_handle().clone();
    let runtime = tauri::async_runtime::spawn_blocking(|| CHECK.get_or_init(check).clone())
        .await
        .map_err(|e| e.to_string())??;
    let handle = app.clone();
    ui(&app, move || {
        INIT.get_or_init(|| start(handle, runtime)).clone()
    })
    .await?;
    for _ in 0..500 {
        if handlers::READY.load(Ordering::Relaxed) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    if !handlers::READY.load(Ordering::Relaxed) {
        return Err("CEF startup timed out".into());
    }
    let scale = window.scale_factor().map_err(|e| e.to_string())? as f32;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| e.to_string())?;
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    let handle = app.clone();
    ui(&app, move || {
        let id = uuid::Uuid::new_v4().to_string();
        let token = uuid::Uuid::new_v4().to_string();
        let url = format!("ws://{addr}/{token}");
        let size = std::sync::Arc::new(Mutex::new((1, 1, scale)));
        let layer = layer::create().ok_or("Missing WebKit backing view")?;
        let Some(browser) = handlers::create_browser(id.clone(), size.clone()) else {
            layer.removeFromSuperlayer();
            return Err("Cannot create browser".into());
        };
        handlers::LIVE.fetch_add(1, Ordering::Relaxed);
        let Some((observer, connection)) =
            devtools::serve(handle, listener, token, id.clone(), &browser)
        else {
            layer.removeFromSuperlayer();
            if let Some(host) = browser.host() {
                host.close_browser(1);
            }
            return Err("No DevTools observer".into());
        };
        VIEWS.with_borrow_mut(|views| {
            views.insert(
                id.clone(),
                Surface {
                    scroll: RefCell::default(),
                    browser,
                    layer,
                    size,
                    _observer: observer,
                    connection,
                },
            )
        });
        Ok(json!({"surface":id,"devtools":url}))
    })
    .await
}

#[tauri::command]
pub fn native_place(
    window: tauri::WebviewWindow,
    surface: String,
    rect: [f64; 4],
    hidden: bool,
) -> Result<(), String> {
    let scale = window.scale_factor().map_err(|e| e.to_string())? as f32;
    if rect.iter().any(|n| !n.is_finite() || n.abs() > 100000.)
        || rect[2..]
            .iter()
            .any(|&n| n < 0. || n * scale as f64 > 8192.)
    {
        return Err("Bad native rectangle".into());
    }
    let hidden = hidden || rect[2] < 1. || rect[3] < 1.;
    let (host, old, new, reset_rate) = VIEWS
        .with_borrow(|views| {
            let v = views.get(&surface)?;
            let host = v.browser.host()?;
            layer::place(&v.layer, rect, hidden);
            let reset_rate = hidden && v.scroll.borrow_mut().hide();
            let mut size = v.size.lock().unwrap();
            let old = *size;
            if !hidden {
                *size = (rect[2].round() as i32, rect[3].round() as i32, scale);
            }
            Some((host, old, *size, reset_rate))
        })
        .ok_or("Unknown surface")?;
    if reset_rate {
        host.set_windowless_frame_rate(scroll::BASE_FPS);
    }
    host.was_hidden(hidden as i32);
    host.set_focus((!hidden) as i32);
    if old.2 != new.2 {
        host.notify_screen_info_changed();
    }
    if old != new {
        host.was_resized();
    }
    Ok(())
}

#[tauri::command]
pub fn native_close(surface: String) {
    drop(VIEWS.with_borrow_mut(|views| views.remove(&surface)));
}

#[tauri::command]
pub fn native_snapshot(surface: String) -> Result<String, String> {
    VIEWS
        .with_borrow(|views| views.contains_key(&surface))
        .then(|| format!("kehikot-native://localhost/{surface}"))
        .ok_or("Unknown surface".into())
}

pub fn scheme(builder: tauri::Builder<tauri::Wry>) -> tauri::Builder<tauri::Wry> {
    builder.register_asynchronous_uri_scheme_protocol(
        "kehikot-native",
        |ctx, request, responder| {
            let id = request.uri().path().trim_start_matches('/').to_owned();
            let _ = ctx.app_handle().run_on_main_thread(move || {
                let bytes = VIEWS.with_borrow(|views| layer::snapshot(&views.get(&id)?.layer));
                responder.respond(
                    tauri::http::Response::builder()
                        .status(if bytes.is_some() { 200 } else { 404 })
                        .header("Content-Type", "image/bmp")
                        .header("Cache-Control", "no-store")
                        .body(bytes.unwrap_or_default())
                        .unwrap(),
                );
            });
        },
    )
}
