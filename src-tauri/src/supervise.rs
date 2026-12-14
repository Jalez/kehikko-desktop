//! Keeping the host this app started alive, and saying so when it cannot.
//!
//! ## The failure this exists for
//!
//! The shell used to start the host, wait for it, show its page — and then
//! never look at it again. A host that crashed left the window on a dead page,
//! and every module the host had started kept its port with nothing left that
//! owned it: the orphans `host.rs` was written to prevent, by another road.
//!
//! So the shell now waits on the child for as long as the app runs. When it
//! exits and nobody asked it to (`stopping` is false, the group is still the
//! one we recorded), the whole process group is reaped first — the modules go
//! with it — and the host is started again, after 1 s, then 2 s. A third
//! failure in a row is not retried: the window goes back to its waiting room
//! and says the host keeps stopping, with a Restart button. A host that stayed
//! up for a minute has its count start again: one crash a day is not a host
//! that cannot start.
//!
//! The loop is `run`, written against `Lifecycle` so the policy is tested
//! without starting anything. The waiting is a blocking `wait` on the child,
//! not a poll: it costs nothing while the host is fine.

use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

/// Failures in a row after which the shell stops retrying and asks.
pub const MAX_FAILURES: u32 = 3;

/// How long a host must have stayed up for its next crash to count as the
/// first again.
pub const STEADY: Duration = Duration::from_secs(60);

/// What to do after the host stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Start it again after this long.
    Restart(Duration),
    /// Stop retrying and ask the person.
    GiveUp,
}

/// The failure count after one more stop, and what to do. Pure.
///
/// `ran_for` is how long it was up; zero for a start that never came up.
pub fn after_stop(failures: u32, ran_for: Duration) -> (u32, Step) {
    let failures = if ran_for >= STEADY { 1 } else { failures + 1 };
    if failures >= MAX_FAILURES {
        return (failures, Step::GiveUp);
    }
    // 1 s, 2 s, 4 s, …: room for a port to be let go, a disk to settle.
    let delay = Duration::from_secs(1u64 << (failures - 1).min(5));
    (failures, Step::Restart(delay))
}

/// How the host ended, as `Lifecycle::wait` sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ended {
    /// It stopped on its own.
    Crashed,
    /// We stopped it: the app is quitting or restarting.
    Stopped,
    /// We stopped it to start it again at once — the host asked, after an update
    /// of its own (`watch_for_restart` in `lib.rs`): no failure, no wait.
    Restart,
}

/// What one start came to, as `Lifecycle::start` sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Started<C> {
    /// Ours, and up.
    Up(C),
    /// A host of this user's that we did not start took the port meanwhile:
    /// shown, never watched or stopped.
    Elsewhere,
    /// It did not come up.
    Down,
}

/// What `run` came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Retrying stopped; the person was asked.
    GaveUp,
    /// The app is going away, or the host is no longer ours to watch.
    Stopped,
}

/// The side effects `run` needs, so its policy can be tested.
pub trait Lifecycle {
    type Child;
    /// Block until the child exits, and say whether we stopped it.
    fn wait(&mut self, child: &mut Self::Child) -> Ended;
    /// Stop what is left of its process group: the modules it started.
    fn clean_up(&mut self, child: Self::Child);
    /// Start the host again and wait until it is up.
    fn start(&mut self) -> Started<Self::Child>;
    /// The host is up again: show its page.
    fn up_again(&mut self);
    /// Say that it keeps stopping and offer Restart.
    fn give_up(&mut self);
    /// Whether the app is going away.
    fn stopping(&self) -> bool;
    fn sleep(&mut self, d: Duration);
    fn now(&self) -> Instant;
}

/// Watch a host that is up until the app goes away, restarting it when it
/// stops on its own.
pub fn run<L: Lifecycle>(life: &mut L, mut child: L::Child) -> Outcome {
    let mut failures = 0;
    let mut since = life.now();
    loop {
        let ended = life.wait(&mut child);
        if ended == Ended::Stopped || life.stopping() {
            return Outcome::Stopped;
        }
        life.clean_up(child);
        let mut ran_for = life.now().saturating_duration_since(since);
        if ended == Ended::Restart {
            match life.start() {
                Started::Up(started) => {
                    child = started;
                    since = life.now();
                    failures = 0;
                    life.up_again();
                    continue;
                }
                Started::Elsewhere => return Outcome::Stopped,
                Started::Down => ran_for = Duration::ZERO,
            }
        }
        loop {
            let (count, step) = after_stop(failures, ran_for);
            failures = count;
            let delay = match step {
                Step::GiveUp => {
                    life.give_up();
                    return Outcome::GaveUp;
                }
                Step::Restart(delay) => delay,
            };
            life.sleep(delay);
            if life.stopping() {
                return Outcome::Stopped;
            }
            match life.start() {
                Started::Up(started) => {
                    child = started;
                    since = life.now();
                    life.up_again();
                    break;
                }
                Started::Elsewhere => return Outcome::Stopped,
                // Did not come up: one more failure, with no time up.
                Started::Down => ran_for = Duration::ZERO,
            }
        }
    }
}

/// Whether a navigation is the waiting room's Restart button.
///
/// The waiting room has no bridge to this program, deliberately (`say` in
/// `lib.rs`), so the button navigates to `restart` on the app's own origin and
/// the shell's navigation handler takes it and cancels the navigation. Only the
/// app's own origin counts: no page served over http can ask for this.
pub fn asks_restart(url: &tauri::Url) -> bool {
    own_origin(url) && url.path() == "/restart"
}

/// Whether `url` is on the app's own origin — the waiting room's — rather
/// than the host's.
pub fn own_origin(url: &tauri::Url) -> bool {
    match url.scheme() {
        "tauri" => url.host_str() == Some("localhost"),
        // How the app's own origin is spelled on Windows and Linux.
        "http" | "https" => url.host_str() == Some("tauri.localhost"),
        _ => false,
    }
}

/// A press of Restart, waited for by the thread that starts the host.
pub struct Signal {
    asked: Mutex<bool>,
    changed: Condvar,
}

impl Signal {
    pub const fn new() -> Self {
        Signal {
            asked: Mutex::new(false),
            changed: Condvar::new(),
        }
    }

    pub fn ask(&self) {
        let mut asked = self.asked.lock().unwrap_or_else(|e| e.into_inner());
        *asked = true;
        self.changed.notify_all();
    }

    /// Block until asked, then forget the ask: one press, one restart.
    pub fn take(&self) {
        let asked = self.asked.lock().unwrap_or_else(|e| e.into_inner());
        let mut asked = self
            .changed
            .wait_while(asked, |a| !*a)
            .unwrap_or_else(|e| e.into_inner());
        *asked = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backs_off_then_gives_up_on_the_third_failure() {
        let quick = Duration::from_secs(1);
        assert_eq!(
            after_stop(0, quick),
            (1, Step::Restart(Duration::from_secs(1)))
        );
        assert_eq!(
            after_stop(1, quick),
            (2, Step::Restart(Duration::from_secs(2)))
        );
        assert_eq!(after_stop(2, quick), (3, Step::GiveUp));
    }

    #[test]
    fn a_host_that_stayed_up_starts_counting_again() {
        assert_eq!(
            after_stop(2, STEADY),
            (1, Step::Restart(Duration::from_secs(1)))
        );
    }

    /// A pretend host: each start says whether it comes up, each wait how it ends.
    struct Fake {
        clock: Instant,
        ends: Vec<(Duration, Ended)>,
        starts: Vec<bool>,
        log: Vec<String>,
        stopping: bool,
    }

    impl Lifecycle for Fake {
        type Child = u32;
        fn wait(&mut self, child: &mut u32) -> Ended {
            let (after, ended) = self.ends.remove(0);
            self.clock += after;
            self.log.push(format!("wait {child} -> {ended:?}"));
            ended
        }
        fn clean_up(&mut self, child: u32) {
            self.log.push(format!("clean {child}"));
        }
        fn start(&mut self) -> Started<u32> {
            let up = self.starts.remove(0);
            self.log.push(format!("start -> {up}"));
            if up {
                Started::Up(self.log.len() as u32)
            } else {
                Started::Down
            }
        }
        fn up_again(&mut self) {
            self.log.push("go".into());
        }
        fn give_up(&mut self) {
            self.log.push("give up".into());
        }
        fn stopping(&self) -> bool {
            self.stopping
        }
        fn sleep(&mut self, d: Duration) {
            self.clock += d;
            self.log.push(format!("sleep {}s", d.as_secs()));
        }
        fn now(&self) -> Instant {
            self.clock
        }
    }

    fn fake(ends: Vec<(Duration, Ended)>, starts: Vec<bool>) -> Fake {
        Fake {
            clock: Instant::now(),
            ends,
            starts,
            log: Vec::new(),
            stopping: false,
        }
    }

    const SOON: Duration = Duration::from_secs(2);

    #[test]
    fn a_crash_is_cleaned_up_and_restarted_and_the_page_shown_again() {
        let mut f = fake(
            vec![(SOON, Ended::Crashed), (SOON, Ended::Stopped)],
            vec![true],
        );
        assert_eq!(run(&mut f, 1), Outcome::Stopped);
        assert_eq!(
            f.log[..4],
            ["wait 1 -> Crashed", "clean 1", "sleep 1s", "start -> true"]
        );
        assert_eq!(f.log[4], "go");
    }

    #[test]
    fn three_failures_in_a_row_ask_the_person() {
        let mut f = fake(
            vec![(SOON, Ended::Crashed), (SOON, Ended::Crashed)],
            vec![true, false],
        );
        assert_eq!(run(&mut f, 1), Outcome::GaveUp);
        assert_eq!(f.log.last().unwrap(), "give up");
        // Crash, restart after 1 s, crash, restart after 2 s that never came up: three.
        assert_eq!(f.log.iter().filter(|l| l.starts_with("sleep")).count(), 2);
        assert!(f.log.contains(&"sleep 2s".to_string()));
    }

    #[test]
    fn an_asked_restart_starts_it_again_at_once_and_counts_no_failure() {
        let mut f = fake(
            vec![(SOON, Ended::Crashed), (SOON, Ended::Restart), (SOON, Ended::Crashed), (SOON, Ended::Stopped)],
            vec![true, true, true],
        );
        assert_eq!(run(&mut f, 1), Outcome::Stopped);
        // The restart in the middle waited for nothing, and the crash after it is a first again (1 s).
        let sleeps: Vec<&String> = f.log.iter().filter(|l| l.starts_with("sleep")).collect();
        assert_eq!(sleeps, ["sleep 1s", "sleep 1s"]);
        let at = f.log.iter().position(|l| l.ends_with("Restart")).unwrap();
        assert!(f.log[at + 1].starts_with("clean"));
        assert_eq!(f.log[at + 2..at + 4], ["start -> true", "go"]);
    }

    #[test]
    fn a_host_that_stopped_because_we_stopped_it_is_left_alone() {
        let mut f = fake(vec![(SOON, Ended::Stopped)], vec![]);
        assert_eq!(run(&mut f, 1), Outcome::Stopped);
        assert_eq!(f.log, ["wait 1 -> Stopped"]);

        let mut f = fake(vec![(SOON, Ended::Crashed)], vec![]);
        f.stopping = true;
        assert_eq!(run(&mut f, 1), Outcome::Stopped);
        assert!(!f
            .log
            .iter()
            .any(|l| l.starts_with("start") || l.starts_with("clean")));
    }

    #[test]
    fn steady_hosts_are_restarted_forever() {
        let ends = (0..10)
            .map(|_| (STEADY, Ended::Crashed))
            .chain([(SOON, Ended::Stopped)])
            .collect();
        let mut f = fake(ends, vec![true; 10]);
        assert_eq!(run(&mut f, 1), Outcome::Stopped);
        assert!(!f.log.contains(&"give up".to_string()));
        assert!(f
            .log
            .iter()
            .filter(|l| l.starts_with("sleep"))
            .all(|l| l == "sleep 1s"));
    }

    #[test]
    fn only_the_apps_own_origin_asks_for_a_restart() {
        let url = |s: &str| s.parse::<tauri::Url>().unwrap();
        assert!(asks_restart(&url("tauri://localhost/restart")));
        assert!(asks_restart(&url("http://tauri.localhost/restart")));
        assert!(!asks_restart(&url("http://127.0.0.1:4170/restart")));
        assert!(!asks_restart(&url("tauri://localhost/index.html")));
        assert!(!asks_restart(&url("tauri://evil/restart")));
        assert!(own_origin(&url("tauri://localhost/index.html")));
        assert!(!own_origin(&url("http://127.0.0.1:4170/")));
    }

    #[test]
    fn one_press_one_restart() {
        let signal = std::sync::Arc::new(Signal::new());
        signal.ask();
        signal.take();
        let s = signal.clone();
        let waiter = std::thread::spawn(move || s.take());
        std::thread::sleep(Duration::from_millis(30));
        assert!(
            !waiter.is_finished(),
            "a second take waits for a second press"
        );
        signal.ask();
        waiter.join().unwrap();
    }
}
