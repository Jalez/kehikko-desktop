//! "Keep working with the lid closed": the one setting this shell keeps for the
//! person, because it is the one that has to outlive the page and be undone by
//! whatever owns the app's lifetime.
//!
//! ## What macOS allows
//!
//! - An idle-sleep assertion (`caffeinate -i`) keeps an OPEN Mac awake. It needs
//!   no admin, and `-w <our pid>` makes it end the moment this process ends,
//!   crash or not.
//! - Nothing short of `pmset disablesleep 1` keeps a Mac awake with its lid
//!   CLOSED and no external display. That is machine-wide and needs an
//!   administrator, so it is asked for through macOS's own prompt
//!   (`do shell script … with administrator privileges`): Kehikot never sees,
//!   holds or stores a password.
//!
//! ## Undo is the important half
//!
//! A Mac that cannot sleep after Kehikot is gone is the failure this file
//! exists to prevent. So:
//!
//! - Before asking for `disablesleep 1`, `set_by_us` is written down in the
//!   machine directory (`lid-closed.json`). It is cleared only once the machine
//!   reads 0 again.
//! - On quit (`quit`), the shell puts `disablesleep` back to 0.
//! - On start, a 1 that `set_by_us` says Kehikot left behind (a crash, a power
//!   cut, a declined prompt at quit) is put back — unless the setting is on and
//!   allowed now, when it is simply kept.
//! - "Only on power" (on by default): on battery the shell puts it back and
//!   says so, and turns it on again when power returns.
//! - A 1 that something else set is shown and left alone.
//! - When putting it back needs the person and they decline, the setting says
//!   plainly that the Mac is still set never to sleep, with a button to try
//!   again; it never asks again on its own until something changes.
//!
//! The machine's real state is read from `pmset -g` (`SleepDisabled`), never
//! assumed from what this file last did.
//!
//! ## The seam
//!
//! Everything that touches the machine is `Power`: reading `pmset -g` and
//! `pmset -g batt`, asking for `disablesleep`, holding the assertion. The
//! logic (`Lid`) takes one, and the tests give it a fake; nothing in a test
//! ever runs `pmset`, `osascript` or `caffeinate`.
//!
//! ## How the page reaches it
//!
//! Two commands on the same door the theme and the updater use
//! (`capabilities/lid.json`, `permissions/lid.toml`): `lid_status` and
//! `set_lid`. The page is Settings › This computer in the host
//! (`src/host/lidClosed.ts` there). A worker thread owns the `Lid`, so a
//! command never waits on macOS's prompt: it answers the latest status, with
//! `busy` while the prompt is up, and the page reads again.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// Why a change was not made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The person cancelled macOS's admin prompt.
    Declined,
    /// It failed for another reason, in the words that came back.
    Failed(String),
}

/// Everything that touches the machine. One small seam, and tests use a fake.
pub trait Power: Send {
    /// `pmset -g`, as text.
    fn settings(&mut self) -> Result<String, String>;
    /// `pmset -g batt`, as text.
    fn source(&mut self) -> Result<String, String>;
    /// Ask macOS, through its own admin prompt, to set `disablesleep`.
    fn set_sleep_disabled(&mut self, on: bool) -> Result<(), Refusal>;
    /// Hold, or let go of, the idle-sleep assertion. Holding twice is one hold.
    fn hold_awake(&mut self, on: bool);
}

/// `SleepDisabled` from `pmset -g`: `Some(true)` when the Mac is set never to
/// sleep. `pmset` lists it only when it is set, so its absence from an answer
/// that is plainly `pmset`'s is `Some(false)`; anything else is `None`.
pub fn sleep_disabled(pmset_g: &str) -> Option<bool> {
    for line in pmset_g.lines() {
        let mut words = line.split_whitespace();
        if words.next() == Some("SleepDisabled") {
            return match words.next() {
                Some("1") => Some(true),
                Some("0") => Some(false),
                _ => None,
            };
        }
    }
    let plainly_pmset = pmset_g.contains("power settings") || pmset_g.contains("Currently in use");
    plainly_pmset.then_some(false)
}

/// Whether the Mac is on power, from `pmset -g batt`. A UPS is a power cut.
pub fn on_power(batt: &str) -> Option<bool> {
    let line = batt.lines().find(|l| l.contains("drawing from"))?;
    if line.contains("'AC Power'") {
        Some(true)
    } else if line.contains("'Battery Power'") || line.contains("'UPS Power'") {
        Some(false)
    } else {
        None
    }
}

/// What is kept in the machine directory. `set_by_us` is the undo record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Saved {
    pub wanted: bool,
    pub only_on_power: bool,
    pub set_by_us: bool,
}

impl Default for Saved {
    fn default() -> Self {
        Saved { wanted: false, only_on_power: true, set_by_us: false }
    }
}

impl Saved {
    fn read(path: &Path) -> Saved {
        let Ok(text) = std::fs::read_to_string(path) else {
            return Saved::default();
        };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
            // A file that cannot be read is treated as "Kehikot may have set
            // it": the worst that does is one check that finds nothing to undo.
            return Saved { set_by_us: true, ..Saved::default() };
        };
        let flag = |k: &str, d: bool| v.get(k).and_then(|x| x.as_bool()).unwrap_or(d);
        Saved {
            wanted: flag("wanted", false),
            only_on_power: flag("onlyOnPower", true),
            set_by_us: flag("setByKehikot", false),
        }
    }

    /// Through a temporary file and a rename: a torn undo record is the one
    /// write here that must not happen.
    fn write(&self, path: &Path) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let body = serde_json::json!({
            "wanted": self.wanted,
            "onlyOnPower": self.only_on_power,
            "setByKehikot": self.set_by_us,
        });
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, body.to_string()).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }
}

/// The one word the page draws the setting from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// `pmset` could not be read: not a Mac, or not this app.
    Unavailable,
    /// macOS is asking the person for an administrator's OK.
    Asking,
    Off,
    /// The Mac stays awake with the lid closed.
    On,
    /// On battery with "Only on power": put back, and on again with power.
    Battery,
    /// Wanted, but macOS's prompt was declined or failed.
    NeedsYou,
    /// Kehikot set it, it should be back, and it is not: the Mac still never sleeps.
    Stuck,
    /// Something other than Kehikot set the Mac never to sleep.
    Elsewhere,
}

impl State {
    pub fn word(self) -> &'static str {
        match self {
            State::Unavailable => "unavailable",
            State::Asking => "asking",
            State::Off => "off",
            State::On => "on",
            State::Battery => "battery",
            State::NeedsYou => "needs-you",
            State::Stuck => "stuck",
            State::Elsewhere => "elsewhere",
        }
    }
}

/// What the page is told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub saved: Saved,
    /// `SleepDisabled`, as `pmset -g` says it now.
    pub machine: Option<bool>,
    pub on_power: Option<bool>,
    pub busy: bool,
    pub error: Option<String>,
}

impl Status {
    /// Whether the Mac should be kept awake now.
    fn should(&self) -> bool {
        self.saved.wanted && !(self.saved.only_on_power && self.on_power == Some(false))
    }

    pub fn state(&self) -> State {
        let Some(machine) = self.machine else {
            return State::Unavailable;
        };
        if self.busy {
            return State::Asking;
        }
        match (self.should(), machine) {
            (true, true) => State::On,
            (true, false) => State::NeedsYou,
            (false, true) if self.saved.set_by_us => State::Stuck,
            (false, true) => State::Elsewhere,
            (false, false) if self.saved.wanted => State::Battery,
            (false, false) => State::Off,
        }
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "version": 1,
            "state": self.state().word(),
            "wanted": self.saved.wanted,
            "onlyOnPower": self.saved.only_on_power,
            "sleepDisabled": self.machine,
            "setByKehikot": self.saved.set_by_us,
            "onPower": self.on_power,
            "busy": self.busy,
            "error": self.error,
        })
    }
}

/// The logic, over any `Power` and any file.
pub struct Lid<P: Power> {
    power: P,
    file: PathBuf,
    status: Status,
    /// A prompt the person declined is not shown again on its own. Cleared by
    /// their next press, or when what the Mac should be changes.
    declined: bool,
    last_should: Option<bool>,
    /// Told before a prompt goes up, so the page can say macOS is asking.
    on_busy: Box<dyn FnMut(&Status) + Send>,
}

impl<P: Power> Lid<P> {
    pub fn new(power: P, file: PathBuf) -> Self {
        let saved = Saved::read(&file);
        Lid {
            power,
            file,
            status: Status { saved, machine: None, on_power: None, busy: false, error: None },
            declined: false,
            last_should: None,
            on_busy: Box::new(|_| {}),
        }
    }

    pub fn on_busy(mut self, f: impl FnMut(&Status) + Send + 'static) -> Self {
        self.on_busy = Box::new(f);
        self
    }

    pub fn status(&self) -> &Status {
        &self.status
    }

    fn read(&mut self) {
        self.status.machine = self.power.settings().ok().and_then(|t| sleep_disabled(&t));
        self.status.on_power = self.power.source().ok().and_then(|t| on_power(&t));
    }

    fn save(&self) {
        self.status.saved.write(&self.file);
    }

    fn ask(&mut self, on: bool) {
        self.status.busy = true;
        (self.on_busy)(&self.status);
        let said = self.power.set_sleep_disabled(on);
        self.status.busy = false;
        match said {
            Ok(()) => self.status.error = None,
            Err(Refusal::Declined) => {
                self.declined = true;
                self.status.error = None;
            }
            Err(Refusal::Failed(why)) => {
                self.declined = true;
                self.status.error = Some(why);
            }
        }
        self.read();
    }

    /// Bring the machine to what the setting asks for now. Start, every tick,
    /// and every press all come here: one rule.
    pub fn settle(&mut self) {
        self.read();
        let should = self.status.should();
        if self.last_should != Some(should) {
            self.declined = false;
            self.last_should = Some(should);
        }
        self.power.hold_awake(should && self.status.machine.is_some());
        match (should, self.status.machine) {
            (true, Some(false)) if !self.declined => {
                // Written down BEFORE asking: a crash with the prompt up still
                // leaves the record the next start undoes from.
                self.status.saved.set_by_us = true;
                self.save();
                self.ask(true);
            }
            (false, Some(true)) if self.status.saved.set_by_us && !self.declined => self.ask(false),
            _ => {}
        }
        if self.status.machine == Some(false) && self.status.saved.set_by_us {
            self.status.saved.set_by_us = false;
            self.save();
        }
    }

    /// The person's press: a change to either switch, or "Try again" (no change).
    pub fn change(&mut self, wanted: Option<bool>, only_on_power: Option<bool>) {
        if let Some(w) = wanted {
            self.status.saved.wanted = w;
        }
        if let Some(o) = only_on_power {
            self.status.saved.only_on_power = o;
        }
        self.save();
        self.declined = false;
        self.settle();
    }

    /// Kehikot is going away: let go of everything it holds. The setting stays
    /// as the person left it; the machine goes back to sleeping.
    pub fn quit(&mut self) {
        self.power.hold_awake(false);
        self.read();
        if self.status.saved.set_by_us && self.status.machine == Some(true) {
            self.ask(false);
        }
        if self.status.machine == Some(false) && self.status.saved.set_by_us {
            self.status.saved.set_by_us = false;
            self.save();
        }
    }

    /// Whether ticking has anything to watch: a wish, or a record to undo.
    fn watching(&self) -> bool {
        self.status.saved.wanted || self.status.saved.set_by_us
    }
}

/// The real machine.
pub struct Mac {
    awake: Option<Child>,
}

impl Mac {
    pub fn new() -> Self {
        Mac { awake: None }
    }
}

fn run(program: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(program).args(args).stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// How long macOS's prompt may wait for the person. Nobody may be there — the
/// lid is closed, and the Mac has just gone on battery — and a prompt nobody
/// answers must not hold the worker (and every later tick) forever. When it
/// runs out the prompt is closed and the setting says what is left undone.
const PROMPT_WAIT: Duration = Duration::from_secs(180);

/// `run`, but given up on after `wait`.
fn run_for(program: &str, args: &[&str], wait: Duration) -> Result<String, String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let deadline = std::time::Instant::now() + wait;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(Duration::from_millis(200)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("Nobody answered macOS’s window in time.".into());
            }
            Err(e) => return Err(e.to_string()),
        }
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// The AppleScript that asks macOS for `disablesleep`. The value is a digit
/// this program chose, never text from the page.
pub fn admin_script(on: bool) -> String {
    format!(
        "do shell script \"/usr/bin/pmset -a disablesleep {}\" with administrator privileges",
        if on { 1 } else { 0 }
    )
}

impl Power for Mac {
    fn settings(&mut self) -> Result<String, String> {
        run("/usr/bin/pmset", &["-g"])
    }

    fn source(&mut self) -> Result<String, String> {
        run("/usr/bin/pmset", &["-g", "batt"])
    }

    fn set_sleep_disabled(&mut self, on: bool) -> Result<(), Refusal> {
        match run_for("/usr/bin/osascript", &["-e", &admin_script(on)], PROMPT_WAIT) {
            Ok(_) => Ok(()),
            // AppleScript's "User canceled." is error -128.
            Err(why) if why.contains("-128") || why.to_lowercase().contains("canceled") => Err(Refusal::Declined),
            Err(why) => Err(Refusal::Failed(why)),
        }
    }

    fn hold_awake(&mut self, on: bool) {
        if let Some(child) = self.awake.as_mut() {
            // Already holding, and still alive: nothing to do.
            if on && matches!(child.try_wait(), Ok(None)) {
                return;
            }
            let _ = child.kill();
            let _ = child.wait();
            self.awake = None;
        }
        if on {
            // `-w` ties the assertion to this process: it ends when we do,
            // however we end.
            let pid = std::process::id().to_string();
            self.awake = Command::new("/usr/bin/caffeinate")
                .args(["-i", "-w", &pid])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .ok();
        }
    }
}

impl Drop for Mac {
    fn drop(&mut self) {
        self.hold_awake(false);
    }
}

/// The file in the machine directory (`~/Library/Application Support/Kehikot`).
pub fn file() -> PathBuf {
    let home = std::env::var("HOME").map(PathBuf::from).unwrap_or_default();
    home.join("Library").join("Application Support").join("Kehikot").join("lid-closed.json")
}

enum Ask {
    Status(Sender<()>),
    Change(Option<bool>, Option<bool>, Sender<()>),
    Quit(Sender<()>),
}

struct Worker {
    to: Sender<Ask>,
    latest: Arc<Mutex<Status>>,
}

static WORKER: OnceLock<Worker> = OnceLock::new();

/// How often the worker looks at the power source and `pmset` while there is
/// something to watch.
const TICK: Duration = Duration::from_secs(5);

/// Start the worker: check what a previous run left behind, then keep the
/// machine where the setting says. Once, from `setup`.
pub fn start() {
    let lid = Lid::new(Mac::new(), file());
    let latest = Arc::new(Mutex::new(lid.status().clone()));
    let (to, from) = channel();
    let seen = latest.clone();
    let lid = lid.on_busy(move |s| {
        if let Ok(mut l) = seen.lock() {
            *l = s.clone();
        }
    });
    let shared = latest.clone();
    std::thread::spawn(move || work(lid, from, shared));
    let _ = WORKER.set(Worker { to, latest });
}

fn work<P: Power>(mut lid: Lid<P>, from: Receiver<Ask>, latest: Arc<Mutex<Status>>) {
    let publish = |lid: &Lid<P>| {
        if let Ok(mut l) = latest.lock() {
            *l = lid.status().clone();
        }
    };
    // First: what a crash, a power cut or a declined prompt left behind.
    lid.settle();
    publish(&lid);
    loop {
        match from.recv_timeout(TICK) {
            Ok(Ask::Status(done)) => {
                lid.settle();
                publish(&lid);
                let _ = done.send(());
            }
            Ok(Ask::Change(w, o, done)) => {
                lid.change(w, o);
                publish(&lid);
                let _ = done.send(());
            }
            Ok(Ask::Quit(done)) => {
                lid.quit();
                publish(&lid);
                let _ = done.send(());
                return;
            }
            Err(RecvTimeoutError::Timeout) => {
                if lid.watching() {
                    lid.settle();
                    publish(&lid);
                }
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// Send one ask, wait a moment for it, and answer the latest status. A prompt
/// that is up answers at once with `busy`; the page reads again.
fn ask(make: impl FnOnce(Sender<()>) -> Ask) -> serde_json::Value {
    let Some(worker) = WORKER.get() else {
        return Status { saved: Saved::default(), machine: None, on_power: None, busy: false, error: None }.json();
    };
    let (done, wait) = channel();
    if worker.to.send(make(done)).is_ok() {
        let _ = wait.recv_timeout(Duration::from_millis(1500));
    }
    let latest = worker.latest.lock().map(|s| s.clone());
    match latest {
        Ok(s) => s.json(),
        Err(_) => serde_json::Value::Null,
    }
}

/// The setting as the machine has it now.
#[tauri::command(async)]
pub fn lid_status() -> serde_json::Value {
    ask(Ask::Status)
}

/// A press: either switch, or neither for "Try again".
#[tauri::command(async)]
pub fn set_lid(wanted: Option<bool>, only_on_power: Option<bool>) -> serde_json::Value {
    ask(|done| Ask::Change(wanted, only_on_power, done))
}

/// From the exit events: put the machine back before going. Harmless the
/// second time. Waits for macOS's prompt, but not forever: a quit that hangs
/// is its own failure, and a 1 left behind is put back on the next start.
pub fn quit() {
    let Some(worker) = WORKER.get() else { return };
    let (done, wait) = channel();
    if worker.to.send(Ask::Quit(done)).is_ok() {
        let _ = wait.recv_timeout(PROMPT_WAIT + Duration::from_secs(10));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    const SET: &str = "System-wide power settings:\n SleepDisabled\t\t1\nCurrently in use:\n standby              1\n sleep                0\n";
    const UNSET: &str = "System-wide power settings:\nCurrently in use:\n standby              1\n sleep                0 (sleep prevented by caffeinate)\n";
    const AC: &str = "Now drawing from 'AC Power'\n -InternalBattery-0 (id=1)\t100%; charged; 0:00 remaining present: true\n";
    const BATTERY: &str = "Now drawing from 'Battery Power'\n -InternalBattery-0 (id=1)\t80%; discharging; 4:00 remaining present: true\n";

    /// A Mac in memory: what `pmset` would say, and what was asked of it.
    #[derive(Clone)]
    struct Fake(Arc<Mutex<Machine>>);

    struct Machine {
        disabled: bool,
        on_power: bool,
        /// What the person does with the next prompts, in order; empty = OK.
        answers: Vec<Result<(), Refusal>>,
        asked: Vec<bool>,
        awake: bool,
        readable: bool,
    }

    impl Fake {
        fn new(disabled: bool) -> Self {
            Fake(Arc::new(Mutex::new(Machine { disabled, on_power: true, answers: vec![], asked: vec![], awake: false, readable: true })))
        }
        fn m(&self) -> std::sync::MutexGuard<'_, Machine> {
            self.0.lock().unwrap()
        }
    }

    impl Power for Fake {
        fn settings(&mut self) -> Result<String, String> {
            let m = self.m();
            if !m.readable {
                return Err("pmset: not found".into());
            }
            Ok(if m.disabled { SET } else { UNSET }.to_string())
        }
        fn source(&mut self) -> Result<String, String> {
            Ok(if self.m().on_power { AC } else { BATTERY }.to_string())
        }
        fn set_sleep_disabled(&mut self, on: bool) -> Result<(), Refusal> {
            let mut m = self.m();
            m.asked.push(on);
            let answer = if m.answers.is_empty() { Ok(()) } else { m.answers.remove(0) };
            if answer.is_ok() {
                m.disabled = on;
            }
            answer
        }
        fn hold_awake(&mut self, on: bool) {
            self.m().awake = on;
        }
    }

    fn scratch() -> PathBuf {
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!("kehikot-lid-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("lid-closed.json")
    }

    fn lid(fake: &Fake, file: &Path) -> Lid<Fake> {
        Lid::new(fake.clone(), file.to_path_buf())
    }

    #[test]
    fn the_state_is_read_from_pmset() {
        assert_eq!(sleep_disabled(SET), Some(true));
        assert_eq!(sleep_disabled(UNSET), Some(false));
        assert_eq!(sleep_disabled(" SleepDisabled 0\n"), Some(false));
        assert_eq!(sleep_disabled(""), None);
        assert_eq!(sleep_disabled("command not found"), None);
        assert_eq!(on_power(AC), Some(true));
        assert_eq!(on_power(BATTERY), Some(false));
        assert_eq!(on_power("Now drawing from 'UPS Power'"), Some(false));
        assert_eq!(on_power(""), None);
    }

    #[test]
    fn the_setting_shows_what_the_machine_says_even_when_something_else_set_it() {
        let fake = Fake::new(true);
        let file = scratch();
        let mut l = lid(&fake, &file);
        l.settle();
        assert_eq!(l.status().state(), State::Elsewhere);
        assert_eq!(l.status().json()["sleepDisabled"], true);
        // Not ours: left alone, never asked to change.
        assert!(fake.m().asked.is_empty());
        l.quit();
        assert!(fake.m().asked.is_empty());
        assert!(fake.m().disabled);
    }

    #[test]
    fn unreadable_pmset_is_unavailable_and_touches_nothing() {
        let fake = Fake::new(false);
        fake.m().readable = false;
        let file = scratch();
        let mut l = lid(&fake, &file);
        l.change(Some(true), None);
        assert_eq!(l.status().state(), State::Unavailable);
        assert!(fake.m().asked.is_empty());
        assert!(!fake.m().awake);
    }

    #[test]
    fn on_and_off() {
        let fake = Fake::new(false);
        let file = scratch();
        let mut l = lid(&fake, &file);
        l.settle();
        assert_eq!(l.status().state(), State::Off);
        assert!(!fake.m().awake);

        l.change(Some(true), None);
        assert_eq!(l.status().state(), State::On);
        assert!(fake.m().disabled);
        assert!(fake.m().awake, "the idle-sleep assertion is held while on");
        assert!(Saved::read(&file).set_by_us);
        assert!(Saved::read(&file).wanted);

        l.change(Some(false), None);
        assert_eq!(l.status().state(), State::Off);
        assert!(!fake.m().disabled);
        assert!(!fake.m().awake);
        assert!(!Saved::read(&file).set_by_us);
        assert_eq!(fake.m().asked, vec![true, false]);
    }

    #[test]
    fn a_declined_prompt_to_turn_on_needs_the_person_and_is_not_asked_again_by_itself() {
        let fake = Fake::new(false);
        fake.m().answers = vec![Err(Refusal::Declined)];
        let file = scratch();
        let mut l = lid(&fake, &file);
        l.change(Some(true), None);
        assert_eq!(l.status().state(), State::NeedsYou);
        assert!(!Saved::read(&file).set_by_us, "nothing was set, so nothing is recorded to undo");
        l.settle();
        l.settle();
        assert_eq!(fake.m().asked, vec![true], "no new prompt on a tick");
        // "Try again".
        l.change(None, None);
        assert_eq!(l.status().state(), State::On);
    }

    #[test]
    fn a_declined_undo_says_the_mac_still_never_sleeps_until_tried_again() {
        let fake = Fake::new(false);
        let file = scratch();
        let mut l = lid(&fake, &file);
        l.change(Some(true), None);
        fake.m().answers = vec![Err(Refusal::Declined)];
        l.change(Some(false), None);
        assert_eq!(l.status().state(), State::Stuck);
        assert!(fake.m().disabled);
        assert!(Saved::read(&file).set_by_us, "the undo record stays");
        l.settle();
        assert_eq!(fake.m().asked, vec![true, false], "no new prompt on a tick");
        l.change(None, None);
        assert_eq!(l.status().state(), State::Off);
        assert!(!fake.m().disabled);
        assert!(!Saved::read(&file).set_by_us);
    }

    #[test]
    fn a_failure_is_said_in_its_own_words() {
        let fake = Fake::new(false);
        fake.m().answers = vec![Err(Refusal::Failed("pmset: boom".into()))];
        let file = scratch();
        let mut l = lid(&fake, &file);
        l.change(Some(true), None);
        assert_eq!(l.status().state(), State::NeedsYou);
        assert_eq!(l.status().json()["error"], "pmset: boom");
    }

    #[test]
    fn battery_puts_it_back_and_power_turns_it_on_again() {
        let fake = Fake::new(false);
        let file = scratch();
        let mut l = lid(&fake, &file);
        l.change(Some(true), None);
        assert_eq!(l.status().state(), State::On);

        fake.m().on_power = false;
        l.settle();
        assert_eq!(l.status().state(), State::Battery);
        assert!(!fake.m().disabled);
        assert!(!fake.m().awake);
        assert!(!Saved::read(&file).set_by_us);

        fake.m().on_power = true;
        l.settle();
        assert_eq!(l.status().state(), State::On);
        assert!(fake.m().disabled);
        assert!(fake.m().awake);
        assert_eq!(fake.m().asked, vec![true, false, true]);
    }

    #[test]
    fn a_declined_prompt_on_battery_is_stuck_and_power_returning_clears_it() {
        let fake = Fake::new(false);
        let file = scratch();
        let mut l = lid(&fake, &file);
        l.change(Some(true), None);
        fake.m().on_power = false;
        fake.m().answers = vec![Err(Refusal::Declined)];
        l.settle();
        assert_eq!(l.status().state(), State::Stuck);
        l.settle();
        assert_eq!(fake.m().asked, vec![true, false]);
        fake.m().on_power = true;
        l.settle();
        assert_eq!(l.status().state(), State::On, "still set, and wanted again: kept, no prompt");
        assert_eq!(fake.m().asked, vec![true, false]);
    }

    #[test]
    fn without_only_on_power_battery_changes_nothing() {
        let fake = Fake::new(false);
        let file = scratch();
        let mut l = lid(&fake, &file);
        l.change(Some(true), Some(false));
        fake.m().on_power = false;
        l.settle();
        assert_eq!(l.status().state(), State::On);
        assert_eq!(fake.m().asked, vec![true]);
        // Turning "Only on power" back on while on battery puts it back.
        l.change(None, Some(true));
        assert_eq!(l.status().state(), State::Battery);
        assert!(!fake.m().disabled);
    }

    #[test]
    fn quit_puts_it_back_and_keeps_the_setting() {
        let fake = Fake::new(false);
        let file = scratch();
        let mut l = lid(&fake, &file);
        l.change(Some(true), None);
        l.quit();
        assert!(!fake.m().disabled);
        assert!(!fake.m().awake);
        let saved = Saved::read(&file);
        assert!(saved.wanted, "the person's choice stays");
        assert!(!saved.set_by_us);
        l.quit();
        assert_eq!(fake.m().asked, vec![true, false], "harmless the second time");
    }

    #[test]
    fn a_crash_left_a_one_behind_and_the_next_start_puts_it_back() {
        // The person had turned it off, and Kehikot crashed before putting it
        // back: a 1 on the machine, and the record saying it was ours.
        let file = scratch();
        Saved { wanted: false, only_on_power: true, set_by_us: true }.write(&file);
        let fake = Fake::new(true);
        let mut l = lid(&fake, &file);
        l.settle();
        assert!(!fake.m().disabled);
        assert_eq!(fake.m().asked, vec![false]);
        assert_eq!(l.status().state(), State::Off);
        assert!(!Saved::read(&file).set_by_us);
    }

    #[test]
    fn a_crash_while_on_is_kept_on_the_next_start_without_a_prompt() {
        let file = scratch();
        Saved { wanted: true, only_on_power: true, set_by_us: true }.write(&file);
        let fake = Fake::new(true);
        let mut l = lid(&fake, &file);
        l.settle();
        assert_eq!(l.status().state(), State::On);
        assert!(fake.m().asked.is_empty());
        assert!(fake.m().awake);
    }

    #[test]
    fn a_crash_while_on_is_put_back_on_a_start_on_battery() {
        let file = scratch();
        Saved { wanted: true, only_on_power: true, set_by_us: true }.write(&file);
        let fake = Fake::new(true);
        fake.m().on_power = false;
        let mut l = lid(&fake, &file);
        l.settle();
        assert_eq!(l.status().state(), State::Battery);
        assert_eq!(fake.m().asked, vec![false]);
    }

    #[test]
    fn a_record_with_nothing_left_on_the_machine_is_cleared_without_a_prompt() {
        let file = scratch();
        Saved { wanted: false, only_on_power: true, set_by_us: true }.write(&file);
        let fake = Fake::new(false);
        let mut l = lid(&fake, &file);
        l.settle();
        assert!(fake.m().asked.is_empty());
        assert!(!Saved::read(&file).set_by_us);
    }

    #[test]
    fn a_crash_with_the_prompt_up_still_leaves_the_record() {
        let file = scratch();
        let fake = Fake::new(false);
        let seen = Arc::new(Mutex::new(None));
        let at_prompt = seen.clone();
        let f = file.clone();
        let mut l = lid(&fake, &file).on_busy(move |s| {
            *at_prompt.lock().unwrap() = Some((s.state(), Saved::read(&f).set_by_us));
        });
        l.change(Some(true), None);
        assert_eq!(*seen.lock().unwrap(), Some((State::Asking, true)));
    }

    #[test]
    fn a_torn_record_is_treated_as_possibly_ours() {
        let file = scratch();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "{\"wanted\": tr").unwrap();
        assert!(Saved::read(&file).set_by_us);
        assert_eq!(Saved::read(&scratch()), Saved::default());
    }

    #[test]
    fn the_admin_script_only_ever_carries_a_digit() {
        assert_eq!(admin_script(true), "do shell script \"/usr/bin/pmset -a disablesleep 1\" with administrator privileges");
        assert_eq!(admin_script(false), "do shell script \"/usr/bin/pmset -a disablesleep 0\" with administrator privileges");
    }

    #[test]
    fn the_page_is_told_the_state_word_and_the_facts() {
        let s = Status { saved: Saved { wanted: true, only_on_power: true, set_by_us: true }, machine: Some(true), on_power: Some(true), busy: false, error: None };
        let j = s.json();
        assert_eq!(j["version"], 1);
        assert_eq!(j["state"], "on");
        assert_eq!(j["onlyOnPower"], true);
        assert_eq!(j["setByKehikot"], true);
    }
}
