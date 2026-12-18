//! A window on the Kehikot workbench, and the owner of the host's lifetime.
//!
//! This program is deliberately small, and the smallness is the design. It
//! starts one process, opens one window on a page that process serves, and
//! stops that process when the window goes away. It does not have a folder
//! picker, a module registry, a settings screen or an opinion about a canvas:
//! the host already has all of those, on a page this window shows. Every line
//! that reimplements one of them is a second copy to keep in agreement with the
//! first.
//!
//! **No module ever touches Tauri's IPC.** A module is an HTTP server on its
//! own origin, framed in an iframe, talking `postMessage` to the page that
//! framed it. That page is the host's, served over http, exactly as in a
//! browser tab. From a module's point of view this window is a browser, and
//! initialization scripts were measured not to reach subframes, so a module
//! cannot see the bridge even if it looks for one.
//!
//! The host's own page reaches it in four places, and only those. This
//! program carried no `invoke_handler` at all until the theme needed to survive
//! a quit — see `remember_theme` at the bottom of this file for what was
//! weighed. The second is the app updater (`update_status`, `check_for_update`
//! and `apply_update`, in `update.rs`): the host's Updates menu is the one
//! place a person sees updates, so it has to be able to ask what the app is
//! doing and to press "restart", and nothing but this program can install an
//! app update. The third is "Keep working with the lid closed" (`lid_status`
//! and `set_lid`, in `lid.rs`): it changes the machine, and only the process
//! that owns the app's lifetime can promise to change it back on quit and
//! check for a leftover on start. The fourth is the feedback dialog's
//! screenshot (`capture_available`, `capture_region`, in `capture.rs`): a
//! module is another site's frame, a page cannot read its pixels, and only the
//! program that owns the window can take that picture. Talk yourself out of
//! the next one before you add it.

mod applog;
mod capture;
mod filewatch;
mod front;
mod host;
mod launch;
mod lid;
mod links;
#[cfg(target_os = "macos")]
mod menu;
mod network;
mod ready;
mod steps;
mod relaunch;
mod rendering;
mod supervise;
mod theme;
mod titlebar;
mod update;

/// Keep the page painting while another app is frontmost, exposed so the probe
/// example can build a window that behaves exactly like the shell's — which is
/// the only way to measure whether it worked, since the shell has no eval
/// hatch. See `rendering.rs` for the measurement and the private-API trade-off.
pub fn keep_rendering_while_backgrounded(window: &tauri::WebviewWindow) {
    rendering::keep_rendering_while_backgrounded(window)
}

/// The title-bar injection, exposed so the probe example can build a window
/// that behaves exactly like the shell's. Nothing else uses it.
pub fn titlebar_script() -> String {
    titlebar::script()
}

/// Whether the window is fullscreen, said to the page. Exposed for the probe.
pub fn fullscreen_script(on: bool) -> String {
    titlebar::fullscreen_script(on)
}

/// Keep the page told whether the window is fullscreen.
///
/// Fullscreen takes the traffic lights away, so the inset that clears them has
/// to go too — otherwise there is a permanent 82-pixel hole in the header where
/// the lights used to be. There is no media query for this in WKWebView
/// (`display-mode: fullscreen` is a PWA feature and answers `browser` here,
/// measured), so the fact is pushed from this side on every resize.
pub fn watch_fullscreen(window: &tauri::WebviewWindow) {
    let w = window.clone();
    let start = w.is_fullscreen().unwrap_or(false);
    let was = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(start));
    let _ = w.eval(titlebar::fullscreen_script(start));
    window.on_window_event(move |event| {
        if matches!(event, tauri::WindowEvent::Resized(_)) {
            let now = w.is_fullscreen().unwrap_or(false);
            if was.swap(now, Ordering::SeqCst) != now {
                let _ = w.eval(titlebar::fullscreen_script(now));
            }
        }
    });
}

use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::Mutex;
use std::time::Duration;
#[cfg(all(target_os="macos", feature="native-web"))]
mod native;
// Exercise the pure repaint policy in the default Rust CI without linking CEF.
#[cfg(all(test, not(all(target_os = "macos", feature = "native-web"))))]
#[path = "native/scroll.rs"]
mod scroll;
use tauri::{Manager, RunEvent, WebviewUrl, WebviewWindowBuilder};

/// The process group of the host we started, or 0 for "we started nothing".
///
/// An atomic rather than a `Mutex` because the terminal-interrupt handler reads
/// it, and taking a lock in a signal handler is how a program deadlocks on the
/// way out — the one moment when hanging is least forgivable.
static GROUP: AtomicI32 = AtomicI32::new(0);

/// Open once the window's first page (the waiting room) has loaded. See `go`.
static ROOM_LOADED: ready::Latch = ready::Latch::new();

/// Set once the app is quitting or restarting itself: a host that stops now
/// was stopped by us, and is not started again. See `supervise.rs`.
static STOPPING: AtomicBool = AtomicBool::new(false);

/// The waiting room's Restart button, pressed.
static RESTART: supervise::Signal = supervise::Signal::new();

/// The host's public port, held by this shell across host restarts (`front.rs`);
/// unset when it could not be held, and the host holds its port itself as before.
static FRONT: std::sync::OnceLock<std::sync::Arc<front::Front>> = std::sync::OnceLock::new();

/// Set when the host is stopped to be started again at once (it asked, after
/// its own update): the supervisor starts it again with no failure counted.
static RESTART_HOST: AtomicBool = AtomicBool::new(false);

/// The quit has been said in the app log once (`ExitRequested` and `Exit` both come).
static QUIT_SAID: AtomicBool = AtomicBool::new(false);

/// What the waiting room was last told, for when it is loaded again: the phase,
/// the words, and the headline when a step of the start set it.
static SAID: Mutex<Option<(&'static str, String, Option<&'static str>)>> = Mutex::new(None);

/// The step the start is on. See `steps.rs`.
static STEPS: Mutex<steps::Steps> = Mutex::new(steps::Steps::new());

pub fn run() {
    // Before any thread exists, because it edits the environment. A relaunch
    // after an update or a restart brings its window forward on its own; see
    // `relaunch.rs` for why a relaunched copy came back behind everything.
    let relaunched = relaunch::take_mark();
    applog::say(applog::Why::Launch, if relaunched { "relaunched by the copy before it" } else { "started" });

    let builder = tauri::Builder::default();

    #[cfg(all(target_os="macos", feature="native-web"))]
    let builder = native::scheme(builder);

    // "Next that needs me", for when a module's frame has the keyboard. See `menu.rs`.
    #[cfg(target_os = "macos")]
    let builder = builder
        .menu(menu::build)
        .on_menu_event(|app, event| menu::pressed(app, event.id().as_ref()));

    builder
        .plugin(tauri_plugin_updater::Builder::new().build())
        .invoke_handler(tauri::generate_handler![
            #[cfg(all(target_os="macos", feature="native-web"))]
            native::native_open,
            #[cfg(all(target_os="macos", feature="native-web"))]
            native::native_place,
            #[cfg(all(target_os="macos", feature="native-web"))]
            native::native_snapshot,
            #[cfg(all(target_os="macos", feature="native-web"))]
            native::native_close,
            remember_theme,
            update::update_status,
            update::check_for_update,
            update::apply_update,
            lid::lid_status,
            lid::set_lid,
            capture::capture_available,
            capture::capture_region
        ])
        .setup(move |app| {
            let plan = host::plan();
            let page_port = plan.page_port();

            // The bundled host's public port, held here so a host restart does
            // not close it under the agent sessions' doors (`front.rs`). Held
            // before anything starts; when it cannot be (something already
            // listens there: a host from before, another program), the host
            // holds it itself, as it always did, and the log says so.
            if let host::Plan::Bundled { port, .. } = &plan {
                match front::Front::open(*port, &host::front_socket()) {
                    Ok(held) => {
                        let _ = FRONT.set(held);
                    }
                    Err(e) => applog::say(applog::Why::Front, &format!("port {port} could not be held by the app ({e}); the host holds it itself")),
                }
            }

            // A release build running the host it carries checks for a newer
            // release in the background and downloads it; the host's page shows
            // it (the contract is in `update.rs`). Not a debug build, and not a window on a checkout: whoever
            // runs the host from a checkout builds this app from source too, and
            // an offer to replace it with a release would be an offer to undo
            // their own build. See `update.rs`.
            let updates = update::mode(matches!(plan, host::Plan::Bundled { .. }));
            if updates != update::Mode::Off {
                grant_commands_to(app, page_port, "update-configured-port", &["allow-update"]);
            }
            update::start(app.handle(), updates);

            // "Keep working with the lid closed": first, put back what a crash
            // or a power cut left behind; then keep the machine where the
            // setting says. See `lid.rs`.
            grant_commands_to(app, page_port, "lid-configured-port", &["allow-lid"]);
            lid::start();

            // The feedback screenshot, on a configured port too. See `capture.rs`.
            grant_commands_to(app, page_port, "capture-configured-port", &["allow-capture"]);
            capture::serve_on(page_port);

            // The theme and the title bar's two window commands, which every
            // host page needs, on whatever port it is on. A checkout's 4181 is
            // granted here, at runtime, and is in no shipped capability file.
            grant_commands_to(app, page_port, "theme-configured-port", &["allow-remember-theme"]);
            grant_commands_to(
                app,
                page_port,
                "titlebar-configured-port",
                &["core:window:allow-start-dragging", "core:window:allow-toggle-maximize"],
            );

            // Read before the window is built, because it decides the very
            // first frame. See `theme.rs`: this is an echo of the host's
            // cookie, not a second opinion about it.
            let seen = theme::remembered();

            // The window opens NOW, on a local page, and says what it is doing.
            // The alternative — block until the host answers, then open — is a
            // dock icon bouncing for forty seconds on a first run while `bun
            // install` runs, with no way to tell that from a hang.
            let mut builder = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title("Kehikot")
                .inner_size(1440.0, 900.0)
                .min_inner_size(900.0, 600.0)
                // Files dropped on the window go to the page, as in a browser.
                // With Tauri's own drop handling on (the default), macOS hands
                // a dropped file to Tauri's event instead, and the page never
                // sees a `drop` carrying it — so dropping a sound onto Settings ›
                // Inbox sounds did nothing. Nothing here listens for Tauri's
                // drop events.
                .disable_drag_drop_handler()
                // The very first frame, before any HTML exists to have an
                // opinion. A window with no background colour is white, and it
                // is on screen before the waiting room has been parsed — so
                // somebody who runs this workbench dark got a white rectangle
                // on every launch that no stylesheet could have prevented.
                //
                // On macOS this reaches two things and misses a third, which is
                // worth knowing before trusting it. It sets the `NSWindow`'s
                // background colour (the frame above), and `underPageBackground`
                // on the webview, which is what WebKit shows around and behind
                // a page that has not painted yet. It does NOT reach the
                // webview's own opaque backdrop: wry only disables that through
                // a private `drawsBackground` key compiled in behind Tauri's
                // `macos-private-api` feature, which is not enabled here and is
                // not worth enabling for this. That is why the waiting room
                // also states its own two colours inline — belt and braces, and
                // the same belt the host's `index.html` wears.
                .background_color(seen.color())
                // The theme, handed to the page before the page is parsed. The
                // waiting room cannot read the host's cookie — different origin
                // — so it is told. See `theme.rs`.
                .initialization_script(theme::script(seen))
                // Injected before every page load, the host's included. See
                // `titlebar.rs` for what it does and what is wrong with doing
                // it this way.
                .initialization_script(titlebar::script())
                // On EVERY page, not only on the transition. The fullscreen
                // flag lives on the document, so a reload — or the first
                // navigation from the waiting room to the host — loses it, and
                // the inset comes back as an 82-pixel hole where the traffic
                // lights are not. Measured: the second page load in fullscreen
                // reported the inset back at 82px before this hook existed.
                // A link out of a module — `target="_blank"`, `window.open` —
                // opens in the browser, and never as a window of this app. See
                // `links.rs`.
                // The waiting room's Restart button. It has no bridge to this
                // program, so it navigates to `restart` on the app's own origin;
                // that navigation is taken here and never happens. See
                // `supervise::asks_restart`.
                .on_navigation(|url| {
                    if supervise::asks_restart(url) {
                        RESTART.ask();
                        return false;
                    }
                    true
                })
                .on_new_window(|url, _features| {
                    links::open_outside(&url);
                    tauri::webview::NewWindowResponse::Deny
                })
                .on_page_load(|webview, payload| {
                    #[cfg(all(target_os="macos", feature="native-web"))]
                    if matches!(payload.event(), tauri::webview::PageLoadEvent::Started) {
                        let _ = webview.run_on_main_thread(native::clear);
                    }
                    let on = webview.is_fullscreen().unwrap_or(false);
                    let _ = webview.eval(titlebar::fullscreen_script(on));
                    // The update's state lives on this side; a page that has
                    // just loaded is told where it is.
                    if matches!(payload.event(), tauri::webview::PageLoadEvent::Finished) {
                        ROOM_LOADED.open();
                        // The waiting room, loaded again after the host gave
                        // up: told what was last said, which it missed.
                        if supervise::own_origin(payload.url()) {
                            say_again(&webview);
                        }
                        update::replay(&webview);
                    }
                });

            // Debug builds with KEHIKOT_UPDATE_DEMO only: a test panel that
            // plays the host's half of the update contract. Not shipped.
            if let Some(harness) = update::demo_harness(updates) {
                builder = builder.initialization_script(harness);
            }

            // The window has no title bar of its own: the page runs to the top
            // of the window and the three lights float over the host's strip.
            #[cfg(target_os = "macos")]
            {
                builder = builder
                    .title_bar_style(tauri::TitleBarStyle::Overlay)
                    .hidden_title(true);
            }

            let window = builder.build()?;
            #[cfg(all(target_os="macos", feature="native-web"))]
            native::install(app, &window, page_port)?;

            // Before anything is shown in it. Without this the page stops
            // painting the moment another app is frontmost — the whole window,
            // not only the terminal — and everything written while you were
            // looking elsewhere arrives in one burst when you come back.
            rendering::keep_rendering_while_backgrounded(&window);

            watch_fullscreen(&window);

            // The person pressed Restart: the window they were looking at comes
            // back in front, never as only an icon in the Dock.
            if relaunched {
                relaunch::bring_forward(&window);
            }

            let handle = app.handle().clone();
            std::thread::spawn(move || {
                let page = format!("http://127.0.0.1:{page_port}/");
                // Start, keep it up, and when it cannot be kept up, wait for
                // the person's Restart and do it all again. One path for the
                // first start and every later one.
                loop {
                    match bring_up(&handle, &plan, &page) {
                        // Not ours to watch or to stop. See `bring_up`.
                        Brought::Adopted => return,
                        Brought::Ours(child) => {
                            go(&handle, &plan, &page);
                            watch_for_restart(handle.clone());
                            let mut life = Shell { handle: &handle, plan: &plan, page: &page };
                            if supervise::run(&mut life, child) == supervise::Outcome::Stopped {
                                return;
                            }
                        }
                        Brought::Failed => {}
                    }
                    if STOPPING.load(Ordering::SeqCst) {
                        return;
                    }
                    RESTART.take();
                    // Nothing said here: the start says its own first step
                    // (`steps.rs`), and saying it here too was one step said twice.
                }
            });

            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error building the Kehikot shell")
        .run(|app, event| {
            // Both, and in this order. `ExitRequested` is where a graceful quit
            // arrives with time to spare; `Exit` catches the paths that skip it.
            // `reap()` is written to be harmless the second time.
            //
            // Then a downloaded update nobody restarted for is installed, so
            // the next launch is the new version — after the reap, because the
            // host being stopped lives inside the bundle being replaced.
            if matches!(event, RunEvent::ExitRequested { .. } | RunEvent::Exit) {
                if !relaunch::asked() && !QUIT_SAID.swap(true, Ordering::SeqCst) {
                    applog::say(applog::Why::Quit, "the app is quitting");
                }
                STOPPING.store(true, Ordering::SeqCst);
                reap();
                // The Mac goes back to sleeping with its lid closed. See `lid.rs`.
                lid::quit();
                update::install_pending(app);
            }
            // Last, when this quit is a restart: the new copy. See `relaunch.rs`.
            #[cfg(all(target_os="macos", feature="native-web"))]
            if matches!(event, RunEvent::Exit) {
                native::stop();
            }
            if matches!(event, RunEvent::Exit) {
                relaunch::start_if_asked(app);
            }
        });
}

/// Start a host from a checkout's `run.sh` and wait for its page port. What
/// this app always did, and what it still does whenever a checkout is named.
fn run_checkout(handle: &tauri::AppHandle, settings: &host::Settings, page: &str) -> Option<std::process::Child> {
    let page_port = settings.api_port + 1;
    let script = match host::startable(&settings.dir) {
        Ok(script) => script,
        Err(refusal) => {
            say(handle, &format!(
                "{}\n\nThat path came from {}.\n\nSet the right one in {} as {{\"hostDir\": \"/path/to/kehikko\"}}, or run this with KEHIKKO_HOST_DIR set, and reopen the window.",
                refusal.sentence(),
                settings.source,
                host::config_path().display()
            ), Phase::Failed);
            return None;
        }
    };

    // Before spawning: is the toolchain even reachable? An app launched from
    // Finder has none of the shell profile that puts `~/.bun/bin` on the path,
    // and `run.sh` ends in `exec bunx`. Without this the window waits two
    // minutes for a port that was never going to open. See `host::launch_path`.
    if host::finds_bun().is_none() {
        say(handle, &format!(
            "No `bun` could be found. An app launched from Finder does not inherit your shell, so \
             `~/.bun/bin` is not on its path — and {} ends in `exec bunx vite`. \
             Install bun where the shell looks (~/.bun/bin, /opt/homebrew/bin, /usr/local/bin), or \
             launch Kehikot from a terminal, where your own path applies.",
            script.display()
        ), Phase::Failed);
        return None;
    }

    step(handle, steps::Step::Launching { checkout: Some(settings.dir.display().to_string()) });
    forget_stale_restart();

    let mut child = match host::start(&settings.dir, &script, settings.api_port) {
        Ok(child) => child,
        Err(e) => {
            say(handle, &format!("Could not run {}: {e}", script.display()), Phase::Failed);
            return None;
        }
    };
    step(handle, steps::Step::Answering);

    // The two minutes are for the case they were chosen for: a first run
    // installs dependencies, and a budget that gave up at five seconds would
    // report a broken host to everybody who had just cloned one.
    // A checkout's stdout stays the terminal (Vite's own colours and prompts),
    // so its page is asked for, not told about.
    let up = wait_until_up(&mut child, ready::silent(), Duration::from_secs(120), || {
        tick_step(handle);
        host::listening(page_port)
    });
    match up {
        ready::Up::Yes => return Some(child),
        ready::Up::Exited(status) => say(handle, &format!(
            "{} stopped on its own ({status}) without anything answering on {page}. \
             Run it in a terminal from {} to see what it printed — the reason is there and it is \
             usually a missing tool, a port already held, or a failed `bun install`.",
            script.display(),
            settings.dir.display()
        ), Phase::Failed),
        ready::Up::TimedOut => say(handle, &format!(
            "The host was started in {} but nothing answered on {page} within two minutes. Look at the terminal this was launched from: run.sh prints why it failed there, and it is usually a port already held or a failed `bun install`.",
            settings.dir.display()
        ), Phase::Failed),
    }
    // What is left of a start that did not come up — a host still trying, or
    // modules it had started — goes, so the next start begins clean.
    reap();
    None
}

/// Start the host this app carries and wait for `/host/health`.
///
/// One port for the page and `/host/*`, no toolchain needed for the host itself
/// (the modules it starts still need bun and git — `PATH` is augmented for them
/// in `host::start_sidecar`), and nothing to install first, so a minute is a
/// generous budget rather than a tight one.
fn run_bundled(handle: &tauri::AppHandle, binary: &std::path::Path, port: u16, page: &str) -> Option<std::process::Child> {
    step(handle, steps::Step::Launching { checkout: None });
    forget_stale_restart();

    // Behind the front: a private port for the host, which the front passes the public one on to.
    let behind = match FRONT.get() {
        Some(_) => match front::spare_port() {
            Ok(listen) => Some(host::Behind { listen, records: host::front_socket() }),
            Err(e) => {
                say(handle, &format!("Could not find a free port for the host to listen on behind {page}: {e}"), Phase::Failed);
                return None;
            }
        },
        None => None,
    };
    let listen = behind.as_ref().map_or(port, |b| b.listen);
    let mut child = match host::start_sidecar(binary, port, behind.as_ref()) {
        Ok(child) => child,
        Err(e) => {
            say(handle, &format!("Could not run the bundled host at {}: {e}", binary.display()), Phase::Failed);
            return None;
        }
    };
    step(handle, steps::Step::Answering);

    // The host says what it is doing, then when it listens; see `ready.rs`.
    let said = match child.stdout.take() {
        Some(stdout) => {
            let heard_by = handle.clone();
            ready::watch(stdout, listen, move |sentence| step(&heard_by, steps::Step::Host(sentence)))
        }
        None => ready::silent(),
    };
    let up = wait_until_up(&mut child, said, Duration::from_secs(60), || {
        tick_step(handle);
        host::healthy_at(listen, port)
    });
    match up {
        ready::Up::Yes => {
            // Held connections, and every new one, go to it now.
            if let Some(front) = FRONT.get() {
                front.up(listen);
            }
            return Some(child);
        }
        ready::Up::Exited(status) => say(handle, &format!(
            "The bundled host stopped on its own ({status}) before answering on {page}. \
             The usual reason is port {port} already held by something that is not a Kehikot host — \
             set another one as {{\"port\": 4171}} in {}, or with KEHIKKO_PORT, and reopen the window.",
            host::config_path().display()
        ), Phase::Failed),
        ready::Up::TimedOut => say(handle, &format!(
            "The bundled host was started but {page}host/health did not answer within a minute. \
             Quit and reopen the window; if it happens again, run {} from a terminal to see what it prints.",
            binary.display()
        ), Phase::Failed),
    }
    // What is left of a start that did not come up — a host still trying, or
    // modules it had started — goes, so the next start begins clean.
    reap();
    None
}

/// A request left over from a restart that never happened (the app was killed
/// between the write and the watch) must not restart this fresh start the
/// moment it is up.
fn forget_stale_restart() {
    let _ = std::fs::remove_file(host::restart_file());
}

/// Record the child as ours, then wait for `answers` — or for the child to exit,
/// whichever comes first. The waiting itself is `ready::wait_for`.
///
/// Waiting on readiness alone is waiting for something that may already have
/// given up: a host can exit in under a second (a missing binary, a held port)
/// and waiting only on the port then sat for the whole budget before saying
/// anything. A budget is for a host that is slow. A child that has exited is not
/// slow, and no longer waits one out.
fn wait_until_up(
    child: &mut std::process::Child,
    said: std::sync::mpsc::Receiver<()>,
    budget: Duration,
    answers: impl Fn() -> bool,
) -> ready::Up<std::process::ExitStatus> {
    // The child led its own process group, so its pid IS the group id. See
    // `host::start` for why the group and not the pid.
    GROUP.store(child.id() as i32, Ordering::SeqCst);
    arm_terminal_signals();
    // Started while the app was quitting (a restart racing a quit): the quit's
    // `reap` may have run before the group was recorded, so stop it here.
    // `STOPPING` is set before that `reap`, so one of the two always sees it.
    if STOPPING.load(Ordering::SeqCst) {
        reap();
    }

    // A `try_wait` that errs says nothing about the child; the budget still
    // bounds the wait.
    ready::wait_for(&said, budget, ready::POLL, answers, || child.try_wait().ok().flatten())
}

/// Send the host's page to the window.
///
/// The same window rather than a second one, so there is exactly one window for
/// the life of the app and no flash of a second one.
///
/// `location.replace` rather than `navigate`, because a navigation adds a
/// history entry and leaves the waiting room one step behind the workbench.
/// WebKit honours back — the mouse button, a two-finger swipe — on its own, so
/// one press landed the window on a page whose only driver, the setup thread,
/// had long finished: "Starting the host…" forever, over a host that was fine.
/// Replacing the entry leaves nothing behind the workbench to go back to, and
/// nothing in the host uses browser history, so back doing nothing loses
/// nothing. A cross-origin `replace` from `tauri://localhost` is a top-level
/// navigation, which the CSP does not restrict.
///
/// At once: a ready page is never held back for the waiting room's drawing.
/// The drawing waits instead — it only appears once the wait has passed 300 ms
/// (`--wait` in `dist/index.html`), so a fast start shows no half-drawn cube
/// to cut off.
///
/// Opened with the host's launch code (`launch.rs`), read afresh from the
/// host's secret file each time — the host keeps one per port, but replaces a
/// file it cannot trust and a person may delete it to rotate it — so the page
/// is given its session; the host then sends the window on to `page` without
/// the code.
fn go(handle: &tauri::AppHandle, plan: &host::Plan, page: &str) {
    let opened = launch::address(plan.api_port(), page);
    let page = opened.as_str();
    step(handle, steps::Step::OpeningPage);
    // Only for the waiting room's own document to have committed (see
    // `ready::Latch`), which is milliseconds after the window is built.
    ROOM_LOADED.wait(Duration::from_secs(3));
    if let Some(window) = handle.get_webview_window("main") {
        /* Parsed only to refuse what is not a URL before it reaches a script;
           the string itself goes in as a JSON literal. */
        if page.parse::<tauri::Url>().is_ok() {
            let _ = window.eval(format!("location.replace({})", quote(page)));
        }
    }

    // Did the title-bar injection find the host's header? The page has no IPC
    // to answer with and is not getting one for a diagnostic, so it answers by
    // appending to the window title — which is hidden, and therefore free to
    // use as a channel. This is the whole of the reporting: a line in the
    // terminal, once, when the injection stopped matching.
    let handle = handle.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(8));
        if let Some(window) = handle.get_webview_window("main") {
            if let Ok(title) = window.title() {
                if title.contains("[no header matched]") {
                    eprintln!(
                        "kehikko-desktop: the title-bar injection found no host header, so the window controls are sitting on top of the page. See src/titlebar.rs."
                    );
                }
            }
        }
    });
}

/// What `say` says. A step of the start is `step` (`steps.rs`).
enum Phase {
    Adopted,
    Failed,
}

/// Put a sentence on the local page.
///
/// This is an `eval` calling a function the page defines, rather than an event
/// the page subscribes to, for one reason: an event listener needs the Tauri
/// JavaScript API on the page, which needs `withGlobalTauri`, which puts an IPC
/// bridge on a window whose whole job is then to navigate to a page full of
/// other people's programs in iframes. The shell needs to say three sentences.
/// It does not need a bridge to say them.
///
/// So: no bridge on the waiting room, and nothing for it to call. (There is one
/// application command now — `remember_theme`, at the bottom of this file — and
/// it goes the other way, from the host's page into this program. It does not
/// weaken this argument; it is what remains after it.) The message is passed as a
/// JSON string and the page sets it with `textContent`, so a directory name
/// with a `<` in it is a directory name and not markup.
fn say(handle: &tauri::AppHandle, message: &str, phase: Phase) {
    let name = match phase {
        Phase::Adopted => "adopted",
        Phase::Failed => "failed",
    };
    // The start is over, one way or the other: its next step is said whatever it is.
    STEPS.lock().unwrap_or_else(|e| e.into_inner()).reset();
    tell(handle, name, message, None);
}

fn tell(handle: &tauri::AppHandle, phase: &'static str, message: &str, headline: Option<&'static str>) {
    *SAID.lock().unwrap_or_else(|e| e.into_inner()) = Some((phase, message.to_string(), headline));
    if let Some(window) = handle.get_webview_window("main") {
        let _ = window.eval(status_script(phase, message, headline));
    }
}

/// The start moved to `next`: said once, however many times it is entered. See `steps.rs`.
fn step(handle: &tauri::AppHandle, next: steps::Step) {
    let said = STEPS.lock().unwrap_or_else(|e| e.into_inner()).enter(next, std::time::Instant::now());
    if let Some(said) = said {
        tell(handle, "starting", &said.detail, Some(said.headline));
    }
}

/// A check the start makes anyway: the step's time, once it is worth saying, and a stuck step.
fn tick_step(handle: &tauri::AppHandle) {
    let said = STEPS.lock().unwrap_or_else(|e| e.into_inner()).tick(std::time::Instant::now());
    if let Some(said) = said {
        tell(handle, "starting", &said.detail, Some(said.headline));
    }
}

fn status_script(phase: &str, message: &str, headline: Option<&str>) -> String {
    format!(
        "window.kehikkoStatus && window.kehikkoStatus({}, {}, {})",
        quote(phase),
        quote(message),
        headline.map_or_else(|| "null".to_string(), quote)
    )
}

/// Tell a waiting room that has just loaded what was last said: it was loaded
/// again after the host's page (`back_to_the_waiting_room`), and missed it.
fn say_again(webview: &tauri::WebviewWindow) {
    let said = SAID.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some((phase, message, headline)) = said {
        let _ = webview.eval(status_script(phase, &message, headline));
    }
}

/// Leave the host's page for the waiting room, to say something there: the
/// host keeps stopping. `say` first, so the room has it when it loads.
fn back_to_the_waiting_room(handle: &tauri::AppHandle) {
    if let Some(window) = handle.get_webview_window("main") {
        if let Ok(url) = WAITING_ROOM.parse::<tauri::Url>() {
            let _ = window.navigate(url);
        }
    }
}

/// The waiting room's address on the app's own origin, as on macOS.
const WAITING_ROOM: &str = "tauri://localhost/index.html";

/// How bringing the host up went.
enum Brought {
    /// We started it and it is up: ours to watch, and to stop.
    Ours(std::process::Child),
    /// Somebody else's host, run as this user, was already up: shown, never
    /// watched or stopped.
    Adopted,
    /// It did not come up; the waiting room says why.
    Failed,
}

/// Adopt the host already on the page's port, or start ours and wait for it.
///
/// Adopt only what runs as this user (`host::owned_by_me`): a listener of
/// anyone else is never shown as the workbench, and the window says what holds
/// the port instead. We only ever kill what we started, because the
/// alternative is this window closing and taking down the host somebody
/// else's terminal is holding.
fn bring_up(handle: &tauri::AppHandle, plan: &host::Plan, page: &str) -> Brought {
    let port = plan.page_port();
    // The port is this shell's own (`front.rs`): nothing on it to adopt or wait out.
    let held = FRONT.get().is_some() && matches!(plan, host::Plan::Bundled { .. });
    if !held && host::listening(port) {
        if !host::owned_by_me(port) {
            say(handle, &format!(
                "Something that is not yours is answering on {page}, so this window will not show it. \
                 It may be another person's Kehikot on this Mac. Set another port as {{\"port\": 4171}} in {}, \
                 or with KEHIKKO_PORT, and press Restart.",
                host::config_path().display()
            ), Phase::Failed);
            return Brought::Failed;
        }
        // Ours, but not a host that answers: the host before this one still going (a restart,
        // a quit and reopen). Its port is waited for, never traded for another: every agent
        // conversation holds its doors by this address (Jalez/kehikko#691, `host::kept_port`).
        if !host::healthy(port) {
            step(handle, steps::Step::PortHeld { port });
            let found = host::wait_for_seat(port, host::PORT_RELEASE_WAIT, host::seat, |pause| {
                std::thread::sleep(pause);
                tick_step(handle);
                pause
            });
            if found == host::Seat::Taken {
                say(handle, &host::port_held_sentence(port, host::PORT_RELEASE_WAIT), Phase::Failed);
                return Brought::Failed;
            }
        }
        if host::listening(port) {
            say(handle, &format!(
                "Found a host already answering on {page}. Using it — this window will not stop it when you quit, because it did not start it."
            ), Phase::Adopted);
            if matches!(plan, host::Plan::Bundled { .. }) {
                host::remember_port(port);
            }
            go(handle, plan, page);
            return Brought::Adopted;
        }
    }
    let started = match plan {
        host::Plan::Checkout(settings) => run_checkout(handle, settings, page),
        host::Plan::Bundled { binary, port } => run_bundled(handle, binary, *port, page),
    };
    // The port it answered on is the one the next launch comes back to (`host::kept_port`).
    if started.is_some() && matches!(plan, host::Plan::Bundled { .. }) {
        host::remember_port(port);
    }
    started.map_or(Brought::Failed, Brought::Ours)
}

/// The supervisor's hands: `supervise::Lifecycle` for the host this app runs.
struct Shell<'a> {
    handle: &'a tauri::AppHandle,
    plan: &'a host::Plan,
    page: &'a str,
}

impl supervise::Lifecycle for Shell<'_> {
    type Child = std::process::Child;

    /// A blocking wait: nothing runs while the host is fine. `reap` (quit,
    /// restart) clears `GROUP` before it signals, so a wait that returns with
    /// `GROUP` no longer this child's group is one we caused.
    fn wait(&mut self, child: &mut Self::Child) -> supervise::Ended {
        let group = child.id() as i32;
        let status = child.wait();
        if GROUP.load(Ordering::SeqCst) == group {
            applog::say(applog::Why::Crash, &format!("the host stopped on its own ({}); it is started again", status.map_or_else(|e| e.to_string(), |s| s.to_string())));
            supervise::Ended::Crashed
        } else if RESTART_HOST.swap(false, Ordering::SeqCst) {
            supervise::Ended::Restart
        } else {
            supervise::Ended::Stopped
        }
    }

    fn clean_up(&mut self, child: Self::Child) {
        eprintln!("kehikko-desktop: the host (pid {}) stopped on its own; its process group is stopped too", child.id());
        reap();
    }

    fn start(&mut self) -> supervise::Started<Self::Child> {
        match bring_up(self.handle, self.plan, self.page) {
            Brought::Ours(child) => supervise::Started::Up(child),
            Brought::Adopted => supervise::Started::Elsewhere,
            Brought::Failed => supervise::Started::Down,
        }
    }

    fn up_again(&mut self) {
        go(self.handle, self.plan, self.page);
    }

    fn give_up(&mut self) {
        applog::say(applog::Why::GaveUp, &format!("the host stopped {} times in a row; the person is asked", supervise::MAX_FAILURES));
        say(self.handle, &format!(
            "The host stopped on its own {} times in a row, so it is not being started again by itself. \
             Press Restart to try once more. If it keeps stopping, run Kehikot from a terminal to see why.",
            supervise::MAX_FAILURES
        ), Phase::Failed);
        back_to_the_waiting_room(self.handle);
    }

    fn stopping(&self) -> bool {
        STOPPING.load(Ordering::SeqCst)
    }

    fn sleep(&mut self, d: Duration) {
        std::thread::sleep(d);
    }

    fn now(&self) -> std::time::Instant {
        std::time::Instant::now()
    }
}

/// A JSON string literal. Enough of an encoder for one string; the alternative
/// is a serialisation dependency carried for this line.
fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '<' => out.push_str("\\u003c"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Stop what we started: TERM the group, give it five seconds, then KILL.
///
/// The grace period is not politeness. The host's `run.sh` traps TERM to stop
/// its API, and every module the host itself started is stopped by the host on
/// its own way out — a KILL first would skip both and leave exactly the ports
/// this program exists to not leave behind.
/// Restart the host when it asks to — only the host, unless a downloaded app
/// update waits, and then the whole app (each said in the app log, `applog.rs`).
///
/// The host's update modal writes `host::restart_file()` after pulling code its
/// server needs to be restarted for. The host is stopped here, explicitly,
/// before restarting, rather than left to the exit events, so it is gone
/// before anything new starts: an app that came back to find the old host
/// still on its port would adopt it — the exact stale server the restart was
/// for.
fn watch_for_restart(handle: tauri::AppHandle) {
    // Once for the life of the app, however many times the host is started.
    static WATCHING: AtomicBool = AtomicBool::new(false);
    if WATCHING.swap(true, Ordering::SeqCst) {
        return;
    }
    // Woken by the kernel when the file appears, never on a timer: see
    // `filewatch.rs`.
    std::thread::spawn(move || loop {
        let file = host::restart_file();
        filewatch::until_exists(&file);
        let _ = std::fs::remove_file(&file);
        // Only the host, unless a downloaded app update waits: then the whole
        // app, so the copy that comes back is the new version. The app staying
        // up keeps the public port held (`front.rs`), so agent sessions keep
        // their doors through the host's restart.
        if !update::has_pending(&handle) && GROUP.load(Ordering::SeqCst) != 0 {
            applog::say(applog::Why::HostUpdate, "the host asked to be restarted; only the host restarts");
            RESTART_HOST.store(true, Ordering::SeqCst);
            reap();
            continue;
        }
        applog::say(applog::Why::AppUpdate, "the host asked to be restarted and an app update waits; the app relaunches");
        STOPPING.store(true, Ordering::SeqCst);
        reap();
        lid::quit();
        update::install_pending(&handle);
        relaunch::relaunch(&handle);
    });
}

pub(crate) fn reap() {
    // New connections are held from now, not passed to a host on its way out.
    if let Some(front) = FRONT.get() {
        front.down();
    }
    let pgid = GROUP.swap(0, Ordering::SeqCst);
    if pgid == 0 {
        return;
    }
    #[cfg(unix)]
    {
        host::stop_group(pgid);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            // ESRCH from signal 0 means the group is gone.
            let alive = unsafe { libc::killpg(pgid, 0) } == 0;
            if !alive {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        host::kill_group(pgid);
    }
}

/// Ctrl-C in the terminal that ran `tauri dev` does not go to the host: we put
/// it in its own process group precisely so it would not. So catch the signal
/// and pass it on ourselves, or a development session leaves behind the very
/// orphans a release build cleans up.
#[cfg(unix)]
fn arm_terminal_signals() {
    unsafe {
        libc::signal(libc::SIGINT, handle_terminal_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, handle_terminal_signal as *const () as libc::sighandler_t);
    }
}

#[cfg(unix)]
extern "C" fn handle_terminal_signal(sig: libc::c_int) {
    // Only async-signal-safe calls here: an atomic load, killpg, _exit. No
    // allocation, no locks, no printing.
    let pgid = GROUP.swap(0, Ordering::SeqCst);
    if pgid != 0 {
        unsafe {
            libc::killpg(pgid, libc::SIGTERM);
        }
    }
    unsafe { libc::_exit(128 + sig) }
}

/// The host's page telling this shell what theme it is showing.
///
/// ## This was the first command, and it was new ground
///
/// Until this existed there was no `invoke_handler` in this program at all, and
/// `say()` above is a small essay on why: the shell says three sentences to the
/// waiting room with `eval`, which needs no bridge, no `withGlobalTauri` and no
/// JavaScript API on a page that is about to frame other people's programs.
/// That argument is still right and still applies — in that direction.
///
/// This direction has no such option. The theme has to be known by the code
/// that builds the window, because the window is painted before any page runs;
/// so a fact that only the page knows has to cross to this side, once, when it
/// changes. The alternatives were weighed and are worse:
///
/// - **Read the cookie from Rust.** It is the browser's cookie jar, in the
///   webview's own storage, and prising it out means either a private WebKit
///   call or a second implementation of the host's decision — which is the one
///   thing `src/host/theme.ts` argues hardest against.
/// - **Reuse the window title as a channel**, the way the title-bar injection
///   reports a missed header. That works because it is a one-shot diagnostic
///   read once, eight seconds in. A preference that changes whenever somebody
///   presses a button would need polling, and polling for a string in a title
///   is a worse mechanism than the one Tauri ships, not a smaller one.
///
/// So: one command, one word, one direction, no reply. Adding a second is a
/// decision to make on its own merits and not a precedent this one sets. (The
/// second, the app updater's, was made on its own: see `update.rs`.)
///
/// ## What keeps it narrow
///
/// The host's page is a **remote** origin as far as Tauri is concerned, and
/// remote content cannot reach an application command unless a capability names
/// it — measured in `tauri`'s `webview/mod.rs`, which rejects the call outright
/// otherwise. `capabilities/theme.json` grants exactly this one command to
/// window `main` at the host's loopback origins (4181, and the bundled 4170), and `permissions/theme.toml`
/// is what makes the command nameable at all. A module cannot call it: an
/// initialization script never reaches a subframe, so a module has no
/// `__TAURI_INTERNALS__` to call through, and the capability would refuse the
/// origin even if it did.
///
/// Nothing is returned and nothing is validated beyond the two words. A word
/// that is not one of them is dropped rather than stored, so the worst a
/// confused caller achieves is leaving the previous answer in place.
#[tauri::command]
fn remember_theme(app: tauri::AppHandle, theme: String) {
    let Some(seen) = theme::from_page(&theme) else {
        return;
    };
    theme::remember(seen);

    // And repaint the window behind the page, so a toggle that happens now is
    // also the colour of the frame this window shows while it is being resized,
    // and of the overscroll at the edges of the canvas. Cheap, and it keeps the
    // running window in the state the next cold start will open in.
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.set_background_color(Some(seen.color()));
    }
}

/// The port the host's page is served on that the static capabilities name:
/// 4170, for the host this app carries. Not `host::HOST_PORTS`, the range the
/// bundled host may take.
///
/// A checkout's 4181 is a developer's port: a release names it in no
/// capability file, and a window on a checkout grants it at runtime like any
/// other configured port.
pub(crate) const GRANTED_PORTS: [u16; 1] = [host::BUNDLED_PORT];

/// Grant a permission's commands to the port the host is actually on, when
/// that is not one the static capabilities already name.
///
/// The static capabilities (`update.json`, `lid.json`, `capture.json`,
/// `theme.json`, `titlebar.json`) name `GRANTED_PORTS`: 4170, the bundled
/// host. A checkout's page (4181) is granted here. And the bundled host's port is configurable
/// (`$KEHIKKO_PORT`, `{"port": …}`), and an Updates menu on 4171 whose
/// "restart" is refused is worse than none. So the one origin
/// this window will show the host on is added at runtime — the same commands,
/// the same window, one more loopback origin, decided by this program and not
/// by the page.
fn grant_commands_to(app: &tauri::App, port: u16, identifier: &str, permissions: &[&str]) {
    if GRANTED_PORTS.contains(&port) {
        return;
    }
    let mut capability = tauri::ipc::CapabilityBuilder::new(identifier)
        .window("main")
        .remote(format!("http://127.0.0.1:{port}"))
        .remote(format!("http://localhost:{port}"));
    for permission in permissions {
        capability = capability.permission(*permission);
    }
    if let Err(e) = app.add_capability(capability) {
        eprintln!("kehikko-desktop: could not grant {permissions:?} to port {port}: {e}");
    }
}

#[cfg(test)]
mod tests {
    /// A release grants the host's page's commands to the bundled host's port
    /// alone; a checkout's dev port is granted at runtime, only to a window on
    /// a checkout (`grant_commands_to`).
    #[test]
    fn no_shipped_capability_names_a_dev_port() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("capabilities");
        let mut seen = 0;
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let cap: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            for url in cap["remote"]["urls"].as_array().into_iter().flatten() {
                let url: tauri::Url = url.as_str().unwrap().parse().unwrap();
                assert_eq!(url.port(), Some(super::host::BUNDLED_PORT), "{} names {url}", path.display());
            }
            seen += 1;
        }
        assert!(seen >= 5);
        assert_eq!(super::GRANTED_PORTS, [super::host::BUNDLED_PORT]);
    }
}
