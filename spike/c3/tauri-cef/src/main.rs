//! C3, phase 3: Chromium off-screen inside Tauri's own event loop and NSApplication (tao and wry at the shell's
//! versions), its frames as IOSurfaces on a layer under the webview, CEF's work scheduled by CEF
//! (`on_schedule_message_pump_work`) instead of polled.
//!
//!   C3_MODE=measure  the Browser bench's sequence, as phase 2, with the layer composited and the pump scheduled
//!   C3_MODE=plain    a container dragged and folded, the layer following the hole (phase 1's lag, with Chromium)
//!   C3_MODE=snap     the same, with the remedy: a still snapshot of the page in the hole while it moves or folds
//!
//! Environment: C3_SCALE (1 or 2), C3_PAGES (the bench's pages, measure mode), C3_OUT (the JSON written),
//! C3_CAPTURES (a directory for window captures, plain and snap modes).

#[path = "../../cef-view/src/driver.rs"]
mod driver;
mod handlers;
mod layer;
mod nsapp;
#[path = "../../cef-view/src/probe.rs"]
mod probe;
mod results;
#[path = "../../cef-view/src/server.rs"]
mod server;

use cef::{args::Args, *};
use serde_json::json;
use std::borrow::Cow;
use std::process::ExitCode;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::WindowBuilder;
use wry::WebViewBuilder;
use wry::http::{Response, header::CONTENT_TYPE};

/// Wakes the loop: CEF asked for work (from any thread), or the page said something.
#[derive(Debug, Clone, Copy)]
pub enum Wake {
    Pump,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Measure,
    Plain,
    Snap,
}

/// The container's body in the move modes, as phase 1: the CEF view is this size.
const HOLE: (i32, i32) = (560, 360);

fn main() -> ExitCode {
    let _loader = {
        let loader = library_loader::LibraryLoader::new(&std::env::current_exe().unwrap(), false);
        assert!(loader.load());
        loader
    };
    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);
    let args = Args::new();
    let cmd = args.as_cmd_line().unwrap();
    let is_browser_process = cmd.has_switch(Some(&CefString::from("type"))) != 1;
    let mut app = handlers::app();
    let ret = execute_process(Some(args.as_main_args()), Some(&mut app), std::ptr::null_mut());
    if !is_browser_process {
        assert!(ret >= 0, "cannot execute non-browser process");
        return 0.into();
    }

    let mode = match std::env::var("C3_MODE").as_deref() {
        Ok("plain") => Mode::Plain,
        Ok("snap") => Mode::Snap,
        _ => Mode::Measure,
    };
    let scale: f32 = std::env::var("C3_SCALE").ok().and_then(|s| s.parse().ok()).unwrap_or(1.0);
    probe::SCALE.set(scale);
    let out = std::env::var("C3_OUT").unwrap_or_else(|_| "c3-tauri.json".into());

    // Tauri's event loop first: it makes tao's NSApplication the application. Then CEF is made to fit it.
    let event_loop = EventLoopBuilder::<Wake>::with_user_event().build();
    let patched = nsapp::patch();
    handlers::set_proxy(event_loop.create_proxy());

    let settings = Settings {
        windowless_rendering_enabled: true as _,
        external_message_pump: true as _,
        ..Default::default()
    };
    assert_eq!(initialize(Some(args.as_main_args()), Some(&settings), Some(&mut app), std::ptr::null_mut()), 1);

    // The pages: the bench's for measuring, a moving pattern for the move modes.
    let pages = match mode {
        Mode::Measure => std::path::PathBuf::from(std::env::var("C3_PAGES").expect("C3_PAGES")),
        _ => {
            let dir = std::env::temp_dir().join("c3-pattern");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("pattern.html"), PATTERN).unwrap();
            dir
        }
    };
    let (origin, reports) = server::start(pages);

    let window = WindowBuilder::new()
        .with_title("c3 tauri cef")
        .with_inner_size(LogicalSize::new(driver::VIEW.0 as f64, driver::VIEW.1 as f64))
        .with_resizable(false)
        .build(&event_loop)
        .unwrap();
    let html = match mode {
        Mode::Measure => MEASURE_PAGE.to_string(),
        Mode::Plain => MOVE_PAGE.replace("__SNAP__", "false"),
        Mode::Snap => MOVE_PAGE.replace("__SNAP__", "true"),
    };
    let webview = WebViewBuilder::new()
        .with_transparent(true)
        .with_custom_protocol("c3".into(), move |_id, request| {
            let path = request.uri().path().to_string();
            if path.starts_with("/snap") {
                let bytes = layer::snapshot();
                return Response::builder().header(CONTENT_TYPE, "image/bmp").header("Cache-Control", "no-store").body(Cow::Owned(bytes)).unwrap();
            }
            Response::builder().header(CONTENT_TYPE, "text/html; charset=utf-8").body(Cow::Owned(html.clone().into_bytes())).unwrap()
        })
        .with_ipc_handler(|request| layer::on_page_message(request.body()))
        .with_url("c3://localhost/page")
        .build(&window)
        .unwrap();
    layer::install(&window, &webview);

    let view = match mode {
        Mode::Measure => driver::VIEW,
        _ => HOLE,
    };
    let mut run = (mode == Mode::Measure).then(|| driver::Driver::new(origin.clone()));
    let mut browser: Option<cef::Browser> = None;
    let started = Instant::now();
    let limit = Duration::from_secs(if mode == Mode::Measure { 120 } else { 40 });
    let mut cpu_move: Vec<(&'static str, Instant, std::collections::HashMap<String, f64>)> = vec![];
    let mut pumps = 0u64;

    event_loop.run(move |event, _, control_flow| {
        if let Event::WindowEvent { event: WindowEvent::CloseRequested, .. } = event {
            *control_flow = ControlFlow::Exit;
            return;
        }
        let now = Instant::now();
        // CEF's own schedule: work when it asked for it, and at least 30 times a second (as cefclient's pump).
        if handlers::due(now) {
            pumps += 1;
            do_message_loop_work();
            handlers::after_work(Instant::now());
        }
        if browser.is_none() && handlers::READY.load(Ordering::Relaxed) {
            browser = handlers::create_browser(view, scale);
            if let (Some(b), false) = (browser.as_ref(), mode == Mode::Measure) {
                if let Some(frame) = b.main_frame() {
                    frame.load_url(Some(&format!("{origin}/pattern").as_str().into()));
                }
            }
        }
        let mut next = handlers::next_due();
        if let (Some(b), Some(run)) = (browser.as_ref(), run.as_mut()) {
            run.tick(b);
            next = next.min(run.next_due());
        }
        // The move modes: the page runs the timeline and says when it moves and when it is done.
        for (name, at) in layer::take_marks() {
            cpu_move.push((name, at, driver::processor_by_kind()));
        }
        let done = run.as_ref().map(|r| r.done).unwrap_or(false) || layer::DONE.load(Ordering::Relaxed);
        if done || started.elapsed() > limit {
            let extra = json!({ "mode": format!("{mode:?}"), "nsApp": patched, "pumpsPerSecond": pumps as f64 / started.elapsed().as_secs_f64() });
            match run.as_ref() {
                Some(r) => results::write_measure(&out, r, &reports, started, extra),
                None => results::write_move(&out, started, extra, &cpu_move),
            }
            *control_flow = ControlFlow::ExitWithCode(0);
            return;
        }
        *control_flow = ControlFlow::WaitUntil(next.min(now + Duration::from_millis(250)));
    });
}

/// The measuring page: all of the window is the hole, said once.
const MEASURE_PAGE: &str = r#"<!doctype html><html><head><style>html,body{margin:0;height:100%;background:transparent}</style></head>
<body><script>
const say = () => window.ipc.postMessage(JSON.stringify({ hole: { x: 0, y: 0, w: innerWidth, h: innerHeight } }))
addEventListener('resize', say); say()
</script></body></html>"#;

/// Chromium's page in the move modes: bands of magenta and cyan sliding, so frames keep coming and any texture
/// pixel is recognisable in a capture.
const PATTERN: &str = r#"<!doctype html><html><head><style>
html,body{margin:0;height:100%;overflow:hidden}
#b{position:absolute;inset:0 -80px 0 0;background:repeating-linear-gradient(90deg,rgb(255,0,255) 0 40px,rgb(0,255,255) 40px 80px);animation:s 1s linear infinite}
@keyframes s{to{transform:translateX(-80px)}}
</style></head><body><div id="b"></div></body></html>"#;

/// The move modes' page: phase 1's container, now on a timeline: still, dragged for 2 s, still, folded and
/// unfolded, still. With SNAP, a still picture of Chromium's frame stands in the hole for every move and fold.
const MOVE_PAGE: &str = r#"<!doctype html><html><head><style>
html,body{margin:0;height:100%;background:transparent;overflow:hidden;font:13px system-ui}
#back{position:absolute;inset:0;background:rgb(30,30,60)}
#box{position:absolute;left:100px;top:80px;width:560px;border:3px solid rgb(0,200,0);background:transparent}
#head{height:28px;background:rgb(0,200,0);color:#000;padding:4px 8px;box-sizing:border-box}
#hole{position:relative;height:360px;background:transparent;overflow:hidden}
#snap{position:absolute;left:0;top:0;width:560px;height:360px;display:none}
#menu{position:absolute;left:180px;top:40px;width:200px;height:140px;background:rgb(255,255,0);border:1px solid #000;z-index:2}
.folded #hole{height:0}
</style></head><body>
<div id="back"></div>
<div id="box"><div id="head">Browser — a container</div><div id="hole"><img id="snap"></div><div id="menu">A menu over the page</div></div>
<script>
const SNAP = __SNAP__
const back = document.getElementById('back'), box = document.getElementById('box'), hole = document.getElementById('hole'), snap = document.getElementById('snap')
const post = (m) => window.ipc.postMessage(JSON.stringify(m))
const frame = () => new Promise((r) => requestAnimationFrame(r))
const wait = (ms) => new Promise((r) => setTimeout(r, ms))
let x = 100, y = 80, frozen = false
function show() {
  box.style.left = x + 'px'; box.style.top = y + 'px'
  const r = hole.getBoundingClientRect(), W = innerWidth, H = innerHeight
  back.style.clipPath = r.height > 0
    ? `polygon(evenodd, 0 0, ${W}px 0, ${W}px ${H}px, 0 ${H}px, 0 0, ${r.left}px ${r.top}px, ${r.left}px ${r.bottom}px, ${r.right}px ${r.bottom}px, ${r.right}px ${r.top}px, ${r.left}px ${r.top}px)`
    : 'none'
  post({ hole: { x: r.left, y: r.top, w: r.width, h: r.height }, frozen })
}
const stats = { freezeMs: [], thawFrames: 2 }
// The remedy: ask the shell for its latest frame, put it in the hole, and only then let the layer go.
async function freeze() {
  if (!SNAP) return
  const t = performance.now()
  snap.src = 'c3://localhost/snap?' + t
  await snap.decode()
  snap.style.display = 'block'
  await frame()
  frozen = true; show()
  stats.freezeMs.push(performance.now() - t)
}
// Back to the live layer: the shell places it where the hole now is; the picture goes once the layer is there.
async function thaw() {
  if (!SNAP) return
  frozen = false; show()
  for (let i = 0; i < stats.thawFrames; i++) await frame()
  snap.style.display = 'none'
}
async function run() {
  show(); await wait(1500)
  post({ mark: 'still' }); await wait(600)
  await freeze()
  post({ mark: 'move-start' })
  const t0 = performance.now()
  for (;;) {
    const t = (performance.now() - t0) / 1000
    if (t > 2.4) break
    x = 100 + 120 * Math.sin(t * 2.1); y = 80 + 60 * Math.cos(t * 1.7) - 60
    show(); await frame()
  }
  post({ mark: 'move-end' })
  await thaw(); await wait(800)
  post({ mark: 'settled' }); await wait(600)
  await freeze()
  post({ mark: 'fold' })
  box.classList.add('folded'); show(); await wait(700)
  box.classList.remove('folded'); show()
  post({ mark: 'unfold' }); await wait(300)
  await thaw(); await wait(800)
  post({ mark: 'end' })
  post({ done: stats })
}
addEventListener('load', run)
</script></body></html>"#;
