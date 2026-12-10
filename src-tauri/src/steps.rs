//! What the waiting room says while Kehikot starts: the one thing being waited
//! on now, and for how long once that is more than a few seconds.
//!
//! ## What was wrong
//!
//! The waiting room's headline was fixed ("Starting the host…") and the shell's
//! sentence under it said the same ("Starting the host…"), so a start, and a
//! restart most of all, showed "Starting the host" twice and named nothing. A
//! host that stopped and was started again said "Starting the host again…" and
//! then, from the start itself, "Starting the host…": one step said twice.
//!
//! ## What it says now
//!
//! One `Step` at a time, each from a real event, never a timer:
//!
//! - `PortHeld`: the host before still holds the port every agent conversation
//!   uses, and the start waits for it (`host::wait_for_seat`).
//! - `Launching`: the host's program is being run.
//! - `Answering`: it runs, and has said nothing yet.
//! - `Host`: the host saying what it is doing, one sentence per line it prints
//!   as `kehikot step: <sentence>` (Jalez/kehikko `server/base/startupTimeline.ts`).
//! - `OpeningPage`: it answers, and the window loads its page.
//!
//! The words change when the step does, and, once a step has taken
//! `SHOW_TIME_AFTER`, when its whole seconds do: on the checks the start
//! already makes (`ready::wait_for` asks every 250 ms), not on a timer of its
//! own. A step past `STUCK_AFTER` says it is the one stuck, and what to do.
//!
//! `Steps` is pure (it is handed the time), so the sequence is tested here.

use std::time::{Duration, Instant};

/// What starts a line the host prints to say what it is doing.
pub const STEP_PREFIX: &str = "kehikot step: ";

/// A step's time is said once it has taken this long.
pub const SHOW_TIME_AFTER: Duration = Duration::from_secs(3);

/// A step that has taken this long says it is stuck, and what to do.
pub const STUCK_AFTER: Duration = Duration::from_secs(30);

/// The sentence in a line the host printed to say what it is doing, if it is one. Pure.
pub fn host_step(line: &str) -> Option<String> {
    let sentence = line.trim().strip_prefix(STEP_PREFIX)?.trim();
    (!sentence.is_empty() && sentence.len() <= 200).then(|| sentence.to_string())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// The host before still holds `port`.
    PortHeld { port: u16 },
    /// The host's program is being run: a checkout's `run.sh` in `checkout`, or the bundled host.
    Launching { checkout: Option<String> },
    /// Running, and nothing said yet.
    Answering,
    /// What the host says it is doing.
    Host(String),
    /// It answers; its page is being opened.
    OpeningPage,
}

impl Step {
    pub fn headline(&self) -> &'static str {
        match self {
            Step::PortHeld { .. } => "Waiting for the last Kehikot to close",
            Step::Launching { .. } => "Starting Kehikot",
            Step::Answering => "Waiting for Kehikot to answer",
            Step::Host(_) => "Kehikot is getting ready",
            Step::OpeningPage => "Opening Kehikot",
        }
    }

    fn sentence(&self) -> String {
        match self {
            Step::PortHeld { port } => format!(
                "Port {port} is still held by the Kehikot that ran before. Every agent conversation reaches Kehikot there, so it starts on the same port."
            ),
            Step::Launching { checkout: Some(dir) } => format!("Running run.sh in {dir}."),
            Step::Launching { checkout: None } => "Running the host program.".to_string(),
            Step::Answering => "The host program is running. Waiting for its first word.".to_string(),
            Step::Host(sentence) => sentence.clone(),
            Step::OpeningPage => "Loading the workbench.".to_string(),
        }
    }

    /// The words under the headline after `waited` on this step.
    pub fn detail(&self, waited: Duration) -> String {
        let mut said = self.sentence();
        if waited >= SHOW_TIME_AFTER {
            said.push_str(&format!(" ({} s)", waited.as_secs()));
        }
        // The port's wait has its own bound and its own sentence when it runs out
        // (`host::port_held_sentence`).
        if waited >= STUCK_AFTER && !matches!(self, Step::PortHeld { .. }) {
            said.push_str(
                " This step is taking much longer than it should. Quit Kehikot (⌘Q) and open it again; \
                 if it stops here again, run Kehikot from a terminal to see what the host prints.",
            );
        }
        said
    }
}

/// What to put on the waiting room.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said {
    pub headline: &'static str,
    pub detail: String,
}

/// The step the start is on, and what was last said of it.
#[derive(Default)]
pub struct Steps {
    now: Option<(Step, Instant)>,
    last: Option<String>,
}

impl Steps {
    pub const fn new() -> Self {
        Steps { now: None, last: None }
    }

    /// The start moved to `step` at `at`. Something to say, or `None` when it is the step already
    /// on (one step said twice is said once), or a late word from the host after its page opened.
    pub fn enter(&mut self, step: Step, at: Instant) -> Option<Said> {
        if let Some((current, _)) = &self.now {
            if *current == step {
                return None;
            }
            if matches!(step, Step::Host(_)) && !matches!(current, Step::Answering | Step::Host(_)) {
                return None;
            }
        }
        self.now = Some((step, at));
        self.last = None;
        self.tick(at)
    }

    /// A check the start made anyway, at `at`: something to say only when the words changed.
    pub fn tick(&mut self, at: Instant) -> Option<Said> {
        let (step, since) = self.now.as_ref()?;
        let detail = step.detail(at.saturating_duration_since(*since));
        if self.last.as_deref() == Some(detail.as_str()) {
            return None;
        }
        self.last = Some(detail.clone());
        Some(Said { headline: step.headline(), detail })
    }

    /// The start ended (it failed, or it is over): the next step is said whatever it is.
    pub fn reset(&mut self) {
        self.now = None;
        self.last = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headlines(steps: &mut Steps, events: &[(Step, u64)], start: Instant) -> Vec<&'static str> {
        events
            .iter()
            .filter_map(|(step, ms)| steps.enter(step.clone(), start + Duration::from_millis(*ms)))
            .map(|said| said.headline)
            .collect()
    }

    #[test]
    fn a_fresh_start_says_each_step_once_in_order() {
        let start = Instant::now();
        let mut steps = Steps::new();
        let said = headlines(&mut steps, &[
            (Step::Launching { checkout: None }, 0),
            (Step::Answering, 20),
            (Step::Host("Opening the database.".into()), 400),
            (Step::Host("Asking git about each project.".into()), 600),
            (Step::OpeningPage, 1500),
        ], start);
        assert_eq!(said, vec![
            "Starting Kehikot",
            "Waiting for Kehikot to answer",
            "Kehikot is getting ready",
            "Kehikot is getting ready",
            "Opening Kehikot",
        ]);
    }

    #[test]
    fn a_restart_says_each_step_once_in_order() {
        let start = Instant::now();
        let mut steps = Steps::new();
        // The host before still on the port; the same step entered again on every check of it.
        let said = headlines(&mut steps, &[
            (Step::PortHeld { port: 4170 }, 0),
            (Step::PortHeld { port: 4170 }, 250),
            (Step::Launching { checkout: None }, 1200),
            // What the restart loop used to say again before the start said it.
            (Step::Launching { checkout: None }, 1201),
            (Step::Answering, 1220),
            (Step::Host("Reading each project's spaces.".into()), 1700),
            (Step::OpeningPage, 2500),
            // A late word from the host after its page opened is not said over it.
            (Step::Host("Getting ready to answer.".into()), 2600),
        ], start);
        assert_eq!(said, vec![
            "Waiting for the last Kehikot to close",
            "Starting Kehikot",
            "Waiting for Kehikot to answer",
            "Kehikot is getting ready",
            "Opening Kehikot",
        ]);
    }

    #[test]
    fn the_headline_never_repeats_the_detail() {
        for step in [
            Step::PortHeld { port: 4170 },
            Step::Launching { checkout: None },
            Step::Launching { checkout: Some("/x".into()) },
            Step::Answering,
            Step::Host("Opening the database.".into()),
            Step::OpeningPage,
        ] {
            assert!(!step.detail(Duration::ZERO).starts_with(step.headline()), "{step:?}");
        }
    }

    #[test]
    fn time_is_said_after_a_few_seconds_and_only_when_it_changes() {
        let start = Instant::now();
        let mut steps = Steps::new();
        assert_eq!(steps.enter(Step::Answering, start).unwrap().detail, "The host program is running. Waiting for its first word.");
        assert_eq!(steps.tick(start + Duration::from_millis(250)), None);
        assert_eq!(steps.tick(start + Duration::from_millis(2900)), None);
        let at_three = steps.tick(start + Duration::from_millis(3000)).unwrap();
        assert!(at_three.detail.ends_with("(3 s)"), "{}", at_three.detail);
        assert_eq!(steps.tick(start + Duration::from_millis(3250)), None);
        assert!(steps.tick(start + Duration::from_millis(4000)).unwrap().detail.ends_with("(4 s)"));
    }

    #[test]
    fn a_stuck_step_says_it_is_the_one_and_what_to_do() {
        let start = Instant::now();
        let mut steps = Steps::new();
        steps.enter(Step::Host("Reading each project's spaces.".into()), start);
        let stuck = steps.tick(start + STUCK_AFTER).unwrap();
        assert_eq!(stuck.headline, "Kehikot is getting ready");
        assert!(stuck.detail.starts_with("Reading each project's spaces. (30 s)"));
        assert!(stuck.detail.contains("Quit Kehikot (⌘Q)"));
        assert!(stuck.detail.contains("run Kehikot from a terminal"));
        // The port's wait has a bound of its own and is never called stuck here.
        assert!(!Step::PortHeld { port: 4170 }.detail(STUCK_AFTER).contains("Quit"));
    }

    #[test]
    fn after_a_reset_the_same_step_is_said_again() {
        let start = Instant::now();
        let mut steps = Steps::new();
        assert!(steps.enter(Step::Launching { checkout: None }, start).is_some());
        steps.reset();
        assert!(steps.enter(Step::Launching { checkout: None }, start).is_some());
    }

    #[test]
    fn reads_the_hosts_step_lines() {
        assert_eq!(host_step("kehikot step: Opening the database.\n"), Some("Opening the database.".into()));
        assert_eq!(host_step("the canvas is at http://127.0.0.1:4170"), None);
        assert_eq!(host_step("kehikot step:   "), None);
        assert_eq!(host_step(&format!("kehikot step: {}", "x".repeat(201))), None);
    }
}
