//! Start a web runtime from its own folder, the way the app will, and say what it cost.
//!
//!   kehikot-web-probe --runtime <folder> --check          check the folder only (nothing is loaded)
//!   kehikot-web-probe --app <some.app> …                  the runtime inside an app (Contents/Frameworks, the manifest
//!                                                          in Contents/Resources), as the shell holds it
//!   kehikot-web-probe --runtime <folder> [--out <json>]   check it, load it, show one page off-screen, stop
//!   … --load-first   the helpers load the framework before their sandbox starts (a runtime outside the app)
//!
//! It prints (and writes to --out) one JSON object. `status` is the folder's (`absent`, `ready`, `refused` with
//! `why`), and `loaded` says whether Chromium was loaded: never for a folder that is not ready. A run that loads it
//! also says, in milliseconds, how long the check took (`checkMs`), loading the framework (`loadMs`), starting CEF
//! (`initMs`), the page's first frame (`firstFrameMs`) and stopping (`shutdownMs`); at rest with the page shown, the
//! helper processes (`helpers`), all memory (`memoryMb`) and processor (`idleCores`); the helpers' process ids (`helperPids`), which
//! whoever ran it checks are gone once it has exited, and how many were still running as it exited (`helpersAtExit`). Exit: 0 ready (and, when loaded, stopped cleanly), 3 refused,
//! 4 absent, 5 a failure while running.
//!
//! The NSApplication is tao's, patched as the shell will patch it, and CEF's work is scheduled by CEF
//! (`external_message_pump`), as in spike C3's phase 3.

#[path = "../nsapp.rs"]
mod nsapp;

use cef::{args::Args, *};
use kehikot_web_runtime_manifest as manifest;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tao::event::Event;
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};

#[derive(Debug, Clone, Copy)]
enum Wake {
    Pump,
}

static PROXY: OnceLock<Mutex<EventLoopProxy<Wake>>> = OnceLock::new();
static SCHEDULED: Mutex<Option<Instant>> = Mutex::new(None);
/// At most this long between turns of CEF's work (cefclient's `kMaxTimerDelay`).
const MAX_DELAY: Duration = Duration::from_millis(33);
static READY: AtomicBool = AtomicBool::new(false);
static CLOSED: AtomicBool = AtomicBool::new(false);
static FRAMES: AtomicU64 = AtomicU64::new(0);
static FIRST_FRAME: OnceLock<Instant> = OnceLock::new();

/// The page shown: still, so the rest it is measured at is the runtime's own.
const PAGE: &str = "data:text/html,<!doctype html><title>probe</title><body style='margin:0;background:%23fafafa;font:16px system-ui'><h1>Kehikot web runtime</h1><p>A still page.</p>";
const VIEW: (i32, i32) = (800, 600);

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

fn due(now: Instant) -> bool {
    let mut s = SCHEDULED.lock().unwrap();
    match *s {
        Some(at) if at <= now => {
            *s = None;
            true
        }
        _ => false,
    }
}

fn after_work(now: Instant) {
    let mut s = SCHEDULED.lock().unwrap();
    if s.is_none() {
        *s = Some(now + MAX_DELAY);
    }
}

fn next_due() -> Instant {
    SCHEDULED.lock().unwrap().unwrap_or_else(|| Instant::now() + MAX_DELAY)
}

#[derive(Clone)]
struct ProbeApp;

wrap_app! {
    struct AppBuilder {
        app: ProbeApp,
    }

    impl App {
        fn on_before_command_line_processing(&self, _process_type: Option<&CefStringUtf16>, command_line: Option<&mut CommandLine>) {
            let Some(command_line) = command_line else { return };
            command_line.append_switch(Some(&"no-startup-window".into()));
            command_line.append_switch(Some(&"noerrdialogs".into()));
            command_line.append_switch(Some(&"hide-crash-restore-bubble".into()));
            command_line.append_switch(Some(&"use-mock-keychain".into()));
        }

        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
            Some(ProcessBuilder::new(ProbeProcess))
        }
    }
}

#[derive(Clone)]
struct ProbeProcess;

wrap_browser_process_handler! {
    struct ProcessBuilder {
        handler: ProbeProcess,
    }

    impl BrowserProcessHandler {
        fn on_context_initialized(&self) {
            READY.store(true, Ordering::Relaxed);
        }

        fn on_schedule_message_pump_work(&self, delay_ms: i64) {
            schedule(delay_ms);
        }
    }
}

#[derive(Clone)]
struct ProbeRender;

wrap_render_handler! {
    struct RenderBuilder {
        handler: ProbeRender,
    }

    impl RenderHandler {
        fn view_rect(&self, _browser: Option<&mut Browser>, rect: Option<&mut Rect>) {
            if let Some(rect) = rect {
                rect.width = VIEW.0;
                rect.height = VIEW.1;
            }
        }

        fn on_accelerated_paint(&self, _browser: Option<&mut Browser>, _type_: PaintElementType, _dirty_rects: Option<&[Rect]>, _info: Option<&AcceleratedPaintInfo>) {
            let _ = FIRST_FRAME.set(Instant::now());
            FRAMES.fetch_add(1, Ordering::Relaxed);
        }
    }
}

#[derive(Clone)]
struct ProbeLife;

wrap_life_span_handler! {
    struct LifeBuilder {
        handler: ProbeLife,
    }

    impl LifeSpanHandler {
        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            CLOSED.store(true, Ordering::Relaxed);
        }
    }
}

wrap_client! {
    struct ClientBuilder {
        render_handler: RenderHandler,
        life_span_handler: LifeSpanHandler,
    }

    impl Client {
        fn render_handler(&self) -> Option<RenderHandler> {
            Some(self.render_handler.clone())
        }

        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(self.life_span_handler.clone())
        }
    }
}

/// This process and every process under it: (pid, resident kilobytes, processor seconds so far, command).
fn tree() -> Vec<(u32, u64, f64, String)> {
    let me = std::process::id();
    let Ok(out) = std::process::Command::new("ps").args(["-A", "-o", "pid=,ppid=,rss=,time=,comm="]).output() else { return vec![] };
    let rows: Vec<(u32, u32, u64, f64, String)> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let mut f = line.split_whitespace();
            Some((f.next()?.parse().ok()?, f.next()?.parse().ok()?, f.next()?.parse().ok()?, seconds(f.next()?)?, f.collect::<Vec<_>>().join(" ")))
        })
        .collect();
    let mut mine = vec![me];
    let mut i = 0;
    while i < mine.len() {
        let parent = mine[i];
        mine.extend(rows.iter().filter(|r| r.1 == parent).map(|r| r.0));
        i += 1;
    }
    rows.iter().filter(|r| mine.contains(&r.0) && !r.4.ends_with("/ps") && r.4 != "ps").map(|r| (r.0, r.2, r.3, r.4.clone())).collect()
}

/// `ps`'s processor time, `[[h:]m:]s.cc`, in seconds.
fn seconds(said: &str) -> Option<f64> {
    said.split(':').try_fold(0.0, |total, part| Some(total * 60.0 + part.parse::<f64>().ok()?))
}

fn alive(pid: u32) -> bool {
    std::process::Command::new("kill").args(["-0", &pid.to_string()]).status().is_ok_and(|s| s.success())
}

fn arg(name: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn say(out: &Option<String>, value: &Value) {
    let text = serde_json::to_string_pretty(value).unwrap();
    println!("{text}");
    if let Some(path) = out {
        let _ = std::fs::write(path, text + "\n");
    }
}

fn ms(d: Duration) -> f64 {
    (d.as_secs_f64() * 10_000.0).round() / 10.0
}

// Sample outside loadMs. Process CPU can include other threads. Faults and switches
// are context for a slow library load, not a diagnosis of disk or scheduler latency.
fn usage() -> Option<libc::rusage> {
    let mut sample = std::mem::MaybeUninit::uninit();
    // SAFETY: getrusage writes the supplied rusage on success only.
    unsafe {
        if libc::getrusage(libc::RUSAGE_SELF, sample.as_mut_ptr()) != 0 {
            return None;
        }
        Some(sample.assume_init())
    }
}

fn cpu_us(sample: &libc::rusage) -> i64 {
    let micros = |t: libc::timeval| t.tv_sec * 1_000_000 + i64::from(t.tv_usec);
    micros(sample.ru_utime) + micros(sample.ru_stime)
}

enum Phase {
    Starting,
    Loading { created: Instant, _browser: Browser },
    Resting { until: Instant, before: Vec<(u32, u64, f64, String)>, at: Instant, browser: Browser },
    Closing { since: Instant, sampled: Instant, requested: Instant, returned: Instant },
}

fn main() -> ExitCode {
    let out = arg("--out");
    let rest = Duration::from_secs(arg("--rest").and_then(|s| s.parse().ok()).unwrap_or(5));
    let begun = Instant::now();
    // `--app`: the runtime as an app holds it, as the shell will find it in itself.
    let (runtime, status) = if let Some(app) = arg("--app").map(PathBuf::from) {
        let contents = app.join("Contents");
        let status = manifest::check_in_app(&contents, manifest::CEF, manifest::this_arch());
        (contents.join("Frameworks"), status)
    } else if let Some(runtime) = arg("--runtime").map(PathBuf::from) {
        let status = manifest::check(&runtime, manifest::CEF, manifest::this_arch());
        (runtime, status)
    } else {
        eprintln!("usage: kehikot-web-probe (--runtime <folder> | --app <some.app>) [--check] [--out <json>]");
        return ExitCode::from(2);
    };
    let check_ms = ms(begun.elapsed());
    let mut result = status.to_json();
    result["checkMs"] = json!(check_ms);
    result["loaded"] = json!(false);
    match status {
        manifest::Status::Absent => {
            say(&out, &result);
            return ExitCode::from(4);
        }
        manifest::Status::Refused { .. } => {
            say(&out, &result);
            return ExitCode::from(3);
        }
        manifest::Status::Ready { .. } if std::env::args().any(|a| a == "--check") => {
            say(&out, &result);
            return ExitCode::SUCCESS;
        }
        manifest::Status::Ready { .. } => {}
    }
    match run(&runtime, rest, result.clone()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            result["error"] = json!(why);
            say(&out, &result);
            ExitCode::from(5)
        }
    }
}

fn run(runtime: &Path, rest: Duration, mut result: Value) -> Result<(), String> {
    let out = arg("--out");
    let framework = runtime.join(manifest::FRAMEWORK);
    let library = framework.join("Chromium Embedded Framework");
    let before_load = usage();
    let loading = Instant::now();
    let c_path = std::ffi::CString::new(library.to_string_lossy().as_bytes()).map_err(|_| "a NUL in the runtime's path")?;
    if load_library(Some(unsafe { &*c_path.as_ptr() })) != 1 {
        return Err(format!("CEF could not load {}", library.display()));
    }
    result["loaded"] = json!(true);
    result["loadMs"] = json!(ms(loading.elapsed()));
    let after_load = usage();
    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);

    // The shell's order: its event loop first (that makes tao's NSApplication the application), then CEF made to fit.
    let event_loop = EventLoopBuilder::<Wake>::with_user_event().build();
    result["nsapp"] = nsapp::patch();
    let _ = PROXY.set(Mutex::new(event_loop.create_proxy()));

    let helper = runtime.join(format!("{}.app/Contents/MacOS/{}", manifest::HELPER, manifest::HELPER));
    let cache = std::env::temp_dir().join(format!("kehikot-web-probe-{}", std::process::id()));
    let settings = Settings {
        windowless_rendering_enabled: 1,
        external_message_pump: 1,
        no_sandbox: 0,
        framework_dir_path: framework.to_string_lossy().as_ref().into(),
        browser_subprocess_path: helper.to_string_lossy().as_ref().into(),
        root_cache_path: cache.to_string_lossy().as_ref().into(),
        ..Default::default()
    };
    if std::env::args().any(|a| a == "--load-first") {
        // Read by the helpers, which inherit this process's environment.
        std::env::set_var("KEHIKOT_WEB_HELPER_LOAD_FIRST", "1");
    }
    let args = Args::new();
    let mut app = AppBuilder::new(ProbeApp);
    let init = Instant::now();
    if initialize(Some(args.as_main_args()), Some(&settings), Some(&mut app), std::ptr::null_mut()) != 1 {
        return Err("CEF did not start (initialize returned 0)".into());
    }

    let deadline = Instant::now() + Duration::from_secs(60);
    let mut phase = Phase::Starting;
    let mut helpers: Vec<(u32, String)> = vec![];
    event_loop.run(move |event, _, flow| {
        let now = Instant::now();
        if matches!(event, Event::UserEvent(Wake::Pump) | Event::NewEvents(_)) && due(now) {
            do_message_loop_work();
            after_work(Instant::now());
        }
        if now > deadline {
            result["error"] = json!("the probe did not finish within 60 seconds");
            say(&out, &result);
            std::process::exit(5);
        }
        phase = match std::mem::replace(&mut phase, Phase::Starting) {
            Phase::Starting if READY.load(Ordering::Relaxed) => {
                result["initMs"] = json!(ms(init.elapsed()));
                let window_info = WindowInfo { windowless_rendering_enabled: 1, shared_texture_enabled: 1, ..Default::default() };
                let browser_settings = BrowserSettings { windowless_frame_rate: 60, ..Default::default() };
                let mut client = ClientBuilder::new(RenderBuilder::new(ProbeRender), LifeBuilder::new(ProbeLife));
                let created = Instant::now();
                match browser_host_create_browser_sync(Some(&window_info), Some(&mut client), Some(&PAGE.into()), Some(&browser_settings), None, None) {
                    Some(browser) => Phase::Loading { created, _browser: browser },
                    None => {
                        result["error"] = json!("CEF made no browser");
                        say(&out, &result);
                        std::process::exit(5);
                    }
                }
            }
            Phase::Loading { created, _browser } => match FIRST_FRAME.get() {
                Some(at) => {
                    result["firstFrameMs"] = json!(ms(at.duration_since(created)));
                    Phase::Resting { until: now + rest, before: tree(), at: now, browser: _browser }
                }
                None => Phase::Loading { created, _browser },
            },
            Phase::Resting { until, before, at, browser } if now >= until => {
                let sampled = Instant::now();
                let after = tree();
                let used: f64 = after.iter().map(|p| p.2).sum::<f64>() - before.iter().map(|p| p.2).sum::<f64>();
                let me = std::process::id();
                helpers = after.iter().filter(|p| p.0 != me).map(|p| (p.0, p.3.rsplit('/').next().unwrap_or(&p.3).to_owned())).collect();
                result["processes"] = json!(helpers.iter().map(|h| h.1.clone()).collect::<Vec<_>>());
                result["helpers"] = json!(helpers.len());
                result["memoryMb"] = json!((after.iter().map(|p| p.1).sum::<u64>() as f64 / 1024.0).round());
                result["idleCores"] = json!((used / now.duration_since(at).as_secs_f64() * 1000.0).round() / 1000.0);
                result["framesAtRest"] = json!(FRAMES.load(Ordering::Relaxed));
                let requested = Instant::now();
                if let Some(host) = browser.host() {
                    host.close_browser(1);
                }
                Phase::Closing { since: now, sampled, requested, returned: Instant::now() }
            }
            Phase::Closing { since, sampled, requested, returned } if CLOSED.load(Ordering::Relaxed) => {
                let stopping = Instant::now();
                shutdown();
                let elapsed = since.elapsed();
                result["shutdownMs"] = json!(ms(elapsed));
                // Serialize only after both measured intervals. The wait ends when
                // the event loop observes CLOSED, including any intervening pump.
                result["shutdownPhasesMs"] = json!({
                    "pumpAndDispatch": ms(sampled - since),
                    "restAccounting": ms(requested - sampled),
                    "closeRequest": ms(returned - requested),
                    "waitForClose": ms(stopping - returned),
                    "cefShutdown": ms(elapsed - (stopping - since)),
                });
                if let (Some(a), Some(b)) = (&before_load, &after_load) {
                    result["loadUsage"] = json!({
                        "cpuUs": cpu_us(b) - cpu_us(a),
                        "minorFaults": b.ru_minflt - a.ru_minflt,
                        "majorFaults": b.ru_majflt - a.ru_majflt,
                        "voluntarySwitches": b.ru_nvcsw - a.ru_nvcsw,
                        "involuntarySwitches": b.ru_nivcsw - a.ru_nivcsw,
                    });
                }
                // Chromium's utility helpers quit when this process does (their link to it closes), not at shutdown:
                // the helpers are named here, and whoever ran the probe checks they are gone once it has exited.
                result["helperPids"] = json!(helpers.iter().map(|h| h.0).collect::<Vec<_>>());
                result["helpersAtExit"] = json!(helpers.iter().filter(|h| alive(h.0)).count());
                let _ = std::fs::remove_dir_all(&cache);
                say(&out, &result);
                std::process::exit(0);
            }
            other => other,
        };
        *flow = ControlFlow::WaitUntil(next_due().min(now + Duration::from_millis(100)));
    });
}
