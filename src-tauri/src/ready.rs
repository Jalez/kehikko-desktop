//! When the host is ready, and nothing later.
//!
//! The window leaves its waiting room the moment the host answers. Nothing
//! holds a ready page back: the waiting room's mark only appears when the wait
//! has already passed 300 ms (`--wait` in `dist/index.html`), so a fast start
//! shows the workbench and no drawing at all.
//!
//! ## Told, then asked
//!
//! The bundled host prints, on the same tick as it starts listening,
//!
//! ```text
//! the canvas is at http://127.0.0.1:<port>
//! ```
//!
//! (`server/server.ts` in Jalez/kehikko, right after `Bun.serve`). Its stdout
//! comes through here, line by line, on to this process's own stdout so
//! nothing is lost from a terminal, and that line wakes the wait at once. Then
//! `/host/health` is asked one time to confirm it is this host on this port.
//!
//! Polling `/host/health` every 250 ms stays, as the fallback: for a host that
//! prints something else, a checkout's `run.sh` (whose page is Vite's, and
//! whose stdout stays a terminal), and anything that closes its stdout early.

use std::io::{BufRead, BufReader, Read, Write};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

/// How often readiness is asked when nothing has said so.
pub const POLL: Duration = Duration::from_millis(250);

/// Is `line` the host saying it listens on `port`? Pure.
pub fn ready_line(line: &str, port: u16) -> bool {
    let Some(rest) = line.trim().strip_prefix("the canvas is at ") else {
        return false;
    };
    let rest = rest.trim_end_matches('/');
    [
        format!("http://127.0.0.1:{port}"),
        format!("http://localhost:{port}"),
    ]
    .iter()
    .any(|url| rest == url)
}

/// Pass `stdout` on to this process's stdout, line by line, and send once on
/// the returned channel when the ready line for `port` goes by.
///
/// It keeps reading to the end whatever happens: a child whose pipe fills up
/// stops, so the reading never stops while the child lives. A write to our own
/// stdout that fails (an app launched from Finder has none worth the name) is
/// dropped, not a reason to stop draining.
///
/// A line where the host says what it is doing (`steps::host_step`) is handed to
/// `heard`, until the ready line: the waiting room shows it.
pub fn watch(stdout: impl Read + Send + 'static, port: u16, heard: impl Fn(String) + Send + 'static) -> Receiver<()> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut told = false;
        let mut reader = BufReader::new(stdout);
        let mut line = Vec::new();
        loop {
            line.clear();
            match reader.read_until(b'\n', &mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            let mut out = std::io::stdout().lock();
            let _ = out.write_all(&line);
            let _ = out.flush();
            drop(out);
            if told {
                continue;
            }
            let text = String::from_utf8_lossy(&line);
            if ready_line(&text, port) {
                told = true;
                let _ = tx.send(());
            } else if let Some(sentence) = crate::steps::host_step(&text) {
                heard(sentence);
            }
        }
        // Dropping `tx` here tells the wait that no line is coming.
    });
    rx
}

/// What waiting for the host came to.
#[derive(Debug, PartialEq, Eq)]
pub enum Up<S> {
    Yes,
    Exited(S),
    TimedOut,
}

/// Wait until the host is ready, it exits, or `budget` runs out.
///
/// `said` is woken by the ready line (`watch`); `healthy` asks the host;
/// `exited` says whether the child is gone. Readiness is asked first, so a host
/// already up is gone to with no wait at all, and asked again the moment the
/// line arrives — never a poll interval later. When `said` can no longer
/// speak (the child closed its stdout, or there is no line to wait for), it
/// polls every `poll`.
pub fn wait_for<S>(
    said: &Receiver<()>,
    budget: Duration,
    poll: Duration,
    healthy: impl Fn() -> bool,
    mut exited: impl FnMut() -> Option<S>,
) -> Up<S> {
    let deadline = Instant::now() + budget;
    let mut listening = true;
    loop {
        if healthy() {
            return Up::Yes;
        }
        if let Some(status) = exited() {
            return Up::Exited(status);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Up::TimedOut;
        }
        let nap = poll.min(left);
        if listening {
            match said.recv_timeout(nap) {
                Ok(()) | Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => listening = false,
            }
        } else {
            std::thread::sleep(nap);
        }
    }
}

/// A door that opens once and stays open: the waiting room having loaded.
///
/// `go` waits on it, because a `location.replace` evaluated before the
/// waiting room's own document has committed can be overtaken by that
/// document's load — and the window would then sit in the waiting room over a
/// host that is up. It is open within milliseconds of the window being built;
/// `wait` is bounded all the same, so it can never hold the page for long.
pub struct Latch {
    open: std::sync::Mutex<bool>,
    changed: std::sync::Condvar,
}

impl Latch {
    pub const fn new() -> Self {
        Latch {
            open: std::sync::Mutex::new(false),
            changed: std::sync::Condvar::new(),
        }
    }

    pub fn open(&self) {
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        *open = true;
        self.changed.notify_all();
    }

    /// Wait until open or `limit` has passed; true when open.
    pub fn wait(&self, limit: Duration) -> bool {
        let open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        let (open, _) = self
            .changed
            .wait_timeout_while(open, limit, |open| !*open)
            .unwrap_or_else(|e| e.into_inner());
        *open
    }
}

/// A channel nothing will ever send on: for a host whose stdout is not read.
pub fn silent() -> Receiver<()> {
    let (_, rx) = mpsc::channel();
    rx
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    #[test]
    fn knows_the_ready_line() {
        assert!(ready_line("the canvas is at http://127.0.0.1:4170\n", 4170));
        assert!(ready_line("the canvas is at http://localhost:4171/", 4171));
        assert!(!ready_line("the canvas is at http://127.0.0.1:4170", 4171));
        assert!(!ready_line("the canvas is at http://127.0.0.1:41700", 4170));
        assert!(!ready_line(
            "kehikko: the canvas is at http://127.0.0.1:4170",
            4170
        ));
        assert!(!ready_line("", 4170));
    }

    #[test]
    fn a_host_already_healthy_is_gone_to_without_waiting() {
        let started = Instant::now();
        let up = wait_for::<()>(
            &silent(),
            Duration::from_secs(60),
            Duration::from_secs(10),
            || true,
            || None,
        );
        assert_eq!(up, Up::Yes);
        assert!(started.elapsed() < Duration::from_millis(50));
    }

    #[test]
    fn the_ready_line_wakes_the_wait_before_the_next_poll() {
        let healthy = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let h = healthy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(40));
            h.store(true, Ordering::SeqCst);
            tx.send(()).unwrap();
            // Kept open, as a live host's stdout is.
            std::thread::sleep(Duration::from_secs(30));
        });
        let started = Instant::now();
        // A poll of ten seconds: only the line can end this quickly.
        let up = wait_for::<()>(
            &rx,
            Duration::from_secs(60),
            Duration::from_secs(10),
            || healthy.load(Ordering::SeqCst),
            || None,
        );
        assert_eq!(up, Up::Yes);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "took {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn falls_back_to_polling_when_no_line_can_come() {
        let calls = std::cell::Cell::new(0);
        let up = wait_for::<()>(
            &silent(),
            Duration::from_secs(5),
            Duration::from_millis(5),
            || {
                calls.set(calls.get() + 1);
                calls.get() >= 4
            },
            || None,
        );
        assert_eq!(up, Up::Yes);
        assert_eq!(calls.get(), 4);
    }

    #[test]
    fn a_child_that_exits_is_said_at_once() {
        let started = Instant::now();
        let up = wait_for(
            &silent(),
            Duration::from_secs(60),
            Duration::from_secs(10),
            || false,
            || Some(1),
        );
        assert_eq!(up, Up::Exited(1));
        assert!(started.elapsed() < Duration::from_millis(50));
    }

    #[test]
    fn a_host_that_never_answers_times_out_on_budget() {
        let started = Instant::now();
        let up = wait_for::<()>(
            &silent(),
            Duration::from_millis(60),
            Duration::from_millis(10),
            || false,
            || None,
        );
        assert_eq!(up, Up::TimedOut);
        assert!(started.elapsed() >= Duration::from_millis(60));
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn watch_passes_lines_through_and_signals_once() {
        let text = "starting\nthe canvas is at http://127.0.0.1:4170\nthe canvas is at http://127.0.0.1:4170\n";
        let rx = watch(std::io::Cursor::new(text.as_bytes().to_vec()), 4170, |_| {});
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)), Ok(()));
        // Then the reader ends with the input, and says nothing more.
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)),
            Err(RecvTimeoutError::Disconnected)
        );
    }

    #[test]
    fn watch_says_nothing_for_another_port() {
        let rx = watch(
            std::io::Cursor::new(b"the canvas is at http://127.0.0.1:4171\n".to_vec()),
            4170,
            |_| {},
        );
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)),
            Err(RecvTimeoutError::Disconnected)
        );
    }

    #[test]
    fn watch_hands_on_the_hosts_steps_until_it_is_ready() {
        let text = "kehikot step: Opening the database.\nsomething else\nkehikot step: Reading each project's spaces.\n\
                    the canvas is at http://127.0.0.1:4170\nkehikot step: Too late.\n";
        let (tx, heard) = mpsc::channel();
        let rx = watch(std::io::Cursor::new(text.as_bytes().to_vec()), 4170, move |s| {
            let _ = tx.send(s);
        });
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)), Ok(()));
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)), Err(RecvTimeoutError::Disconnected));
        let heard: Vec<String> = heard.try_iter().collect();
        assert_eq!(heard, vec!["Opening the database.", "Reading each project's spaces."]);
    }

    #[test]
    fn the_latch_lets_through_once_open_and_never_waits_long() {
        let latch = Arc::new(Latch::new());
        let started = Instant::now();
        assert!(!latch.wait(Duration::from_millis(20)));
        assert!(started.elapsed() < Duration::from_secs(1));
        let l = latch.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            l.open();
        });
        assert!(latch.wait(Duration::from_secs(10)));
        let again = Instant::now();
        assert!(latch.wait(Duration::from_secs(10)));
        assert!(again.elapsed() < Duration::from_millis(50));
    }

    /// The waiting room never holds a ready page: no minimum time in `go`, and
    /// the mark only appears once the wait has passed 300 ms.
    #[test]
    fn nothing_holds_a_ready_page_back() {
        let lib = include_str!("lib.rs");
        assert!(
            !lib.contains("MARK_DRAWN"),
            "a minimum splash time came back"
        );
        let go = &lib[lib.find("fn go(").expect("go")..];
        let go = &go[..go.find("\n}\n").expect("end of go")];
        assert!(
            !go.contains("sleep(") || go.find("sleep(") > go.find("location.replace"),
            "go() waits before leaving"
        );
        let page = include_str!("../../dist/index.html");
        assert!(
            page.contains("--wait: 0.3s"),
            "the mark must wait 300 ms before it appears"
        );
        assert!(
            page.contains("body[data-phase='failed'] main"),
            "a failure is shown at once"
        );
    }
}
