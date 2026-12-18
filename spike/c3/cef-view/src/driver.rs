//! The run: the same steps the Browser module's bench takes in Chrome (`bench/smooth/chrome.ts`), here sent to
//! the off-screen browser through CEF's own input calls, one step at a time from the main loop.

use cef::{BrowserHost, ImplBrowser, ImplBrowserHost, ImplFrame, KeyEvent, KeyEventType, MouseButtonType, MouseEvent};
use std::collections::HashMap;
use std::time::{Duration, Instant};

pub const VIEW: (i32, i32) = (1000, 700);
const ROUNDS: usize = 15;

#[derive(Clone, Copy, Debug)]
enum Step {
    Load(&'static str),
    Move,
    Click,
    Key,
    Wheel(i32),
    /// Turn the wheel `n` steps of `dy` at 60 a second.
    Wheel60(usize, i32),
    Report(&'static str),
    Cpu(&'static str),
    Dump,
    Mark(&'static str),
    Done,
}

pub struct Driver {
    steps: Vec<(Step, u64)>,
    at: usize,
    next: Instant,
    origin: String,
    wheel60: Option<(usize, usize, i32, Instant)>,
    /// Each input sent, by kind, and when.
    pub sends: Vec<(&'static str, Instant)>,
    pub marks: Vec<(&'static str, Instant)>,
    /// Processor seconds of this program and its helpers, by kind, at each mark.
    pub cpu: Vec<(&'static str, Instant, HashMap<String, f64>)>,
    pub done: bool,
}

impl Driver {
    pub fn new(origin: String) -> Self {
        let mut steps: Vec<(Step, u64)> = vec![(Step::Mark("load-react"), 0), (Step::Load("/react"), 1500), (Step::Move, 100)];
        for _ in 0..ROUNDS {
            steps.push((Step::Click, 350));
        }
        for _ in 0..ROUNDS {
            steps.push((Step::Key, 350));
        }
        steps.push((Step::Report("react"), 300));
        steps.push((Step::Load("/long"), 1500));
        steps.push((Step::Move, 100));
        for _ in 0..ROUNDS {
            steps.push((Step::Wheel(-100), 350));
        }
        steps.push((Step::Report("long"), 300));
        steps.push((Step::Cpu("wheel60-start"), 0));
        steps.push((Step::Mark("wheel60-start"), 0));
        steps.push((Step::Wheel60(180, -40), 300));
        steps.push((Step::Mark("wheel60-end"), 0));
        steps.push((Step::Cpu("wheel60-end"), 0));
        steps.push((Step::Report("long60"), 300));
        steps.push((Step::Cpu("still-start"), 3000));
        steps.push((Step::Cpu("still-end"), 0));
        steps.push((Step::Load("/quality"), 1500));
        steps.push((Step::Dump, 500));
        steps.push((Step::Done, 0));
        Self { steps, at: 0, next: Instant::now() + Duration::from_millis(1500), origin, wheel60: None, sends: vec![], marks: vec![], cpu: vec![], done: false }
    }

    /// When the next step is due: a loop that sleeps between CEF's scheduled work wakes for it.
    pub fn next_due(&self) -> Instant {
        match self.wheel60 {
            Some((sent, _, _, start)) => start + Duration::from_micros(16_667 * sent as u64),
            None => self.next,
        }
    }

    /// Take whatever step is due. Called on every turn of the main loop.
    pub fn tick(&mut self, browser: &cef::Browser) {
        let Some(host) = browser.host() else { return };
        let now = Instant::now();
        if let Some((sent, total, dy, start)) = self.wheel60 {
            let due = start + Duration::from_micros(16_667 * sent as u64);
            if now >= due {
                wheel(&host, dy);
                self.sends.push(("wheel60", now));
                if sent + 1 >= total {
                    self.wheel60 = None;
                    self.next = now + Duration::from_millis(300);
                } else {
                    self.wheel60 = Some((sent + 1, total, dy, start));
                }
            }
            return;
        }
        if self.done || now < self.next || self.at >= self.steps.len() {
            return;
        }
        let (step, after) = self.steps[self.at];
        self.at += 1;
        self.next = now + Duration::from_millis(after);
        let centre = MouseEvent { x: VIEW.0 / 2, y: VIEW.1 / 2, modifiers: 0 };
        match step {
            Step::Load(path) => {
                if let Some(frame) = browser.main_frame() {
                    frame.load_url(Some(&format!("{}{}", self.origin, path).as_str().into()));
                }
                self.sends.push(("load", now));
            }
            Step::Move => {
                host.set_focus(1);
                host.send_mouse_move_event(Some(&centre), 0);
            }
            Step::Click => {
                host.send_mouse_click_event(Some(&centre), MouseButtonType::LEFT, 0, 1);
                host.send_mouse_click_event(Some(&centre), MouseButtonType::LEFT, 1, 1);
                self.sends.push(("click", now));
            }
            Step::Key => {
                for (type_, ch) in [(KeyEventType::RAWKEYDOWN, 0u16), (KeyEventType::CHAR, 'a' as u16), (KeyEventType::KEYUP, 0u16)] {
                    let event = KeyEvent {
                        size: std::mem::size_of::<cef::sys::cef_key_event_t>(),
                        type_,
                        modifiers: 0,
                        windows_key_code: 65,
                        native_key_code: 0, // kVK_ANSI_A
                        is_system_key: 0,
                        character: if ch == 0 { 'a' as u16 } else { ch },
                        unmodified_character: 'a' as u16,
                        focus_on_editable_field: 0,
                    };
                    host.send_key_event(Some(&event));
                }
                self.sends.push(("key", now));
            }
            Step::Wheel(dy) => {
                wheel(&host, dy);
                self.sends.push(("wheel", now));
            }
            Step::Wheel60(n, dy) => {
                self.wheel60 = Some((0, n, dy, now));
            }
            Step::Report(key) => {
                if let Some(frame) = browser.main_frame() {
                    let code = format!(
                        "fetch('{}/report?k={}', {{ method: 'POST', body: JSON.stringify({{ r: window.__r, \
                         fcp: (performance.getEntriesByName('first-contentful-paint')[0] || {{}}).startTime, \
                         dpr: devicePixelRatio, w: innerWidth, h: innerHeight }}) }})",
                        self.origin, key
                    );
                    frame.execute_java_script(Some(&code.as_str().into()), None, 0);
                }
            }
            Step::Cpu(name) => self.cpu.push((name, now, processor_by_kind())),
            Step::Dump => {
                // A still page paints no more frames by itself: ask for one.
                crate::probe::DUMP.set(true);
                host.invalidate(cef::PaintElementType::default());
            }
            Step::Mark(name) => self.marks.push((name, now)),
            Step::Done => self.done = true,
        }
    }
}

fn wheel(host: &BrowserHost, dy: i32) {
    let centre = MouseEvent { x: VIEW.0 / 2, y: VIEW.1 / 2, modifiers: 0 };
    host.send_mouse_wheel_event(Some(&centre), 0, dy);
}

/// This program and every process under it (CEF's helpers), their processor seconds by kind: the browser process
/// is this one; a helper is named by its `--type=` (renderer, gpu-process, utility).
pub fn processor_by_kind() -> HashMap<String, f64> {
    let me = std::process::id();
    let out = std::process::Command::new("/bin/ps").args(["-A", "-o", "pid=,ppid=,time=,command="]).output();
    let text = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    let rows: Vec<(u32, u32, f64, String)> = text
        .lines()
        .filter_map(|line| {
            let mut it = line.split_whitespace();
            let pid = it.next()?.parse().ok()?;
            let ppid = it.next()?.parse().ok()?;
            let time = it.next()?;
            let mut secs = 0.0;
            for part in time.split(':') {
                secs = secs * 60.0 + part.parse::<f64>().unwrap_or(0.0);
            }
            Some((pid, ppid, secs, it.collect::<Vec<_>>().join(" ")))
        })
        .collect();
    let mut ours = vec![me];
    let mut grew = true;
    while grew {
        grew = false;
        for (pid, ppid, _, _) in &rows {
            if ours.contains(ppid) && !ours.contains(pid) {
                ours.push(*pid);
                grew = true;
            }
        }
    }
    let mut by = HashMap::new();
    for (pid, _, secs, command) in &rows {
        // WebKit's processes (the webview's page, GPU, network) are launched by the system, not by this program.
        if command.contains("com.apple.WebKit") {
            *by.entry("webkit".to_string()).or_insert(0.0) += secs;
            continue;
        }
        if !ours.contains(pid) {
            continue;
        }
        let kind = if *pid == me {
            "browser".to_string()
        } else {
            command.split_whitespace().find_map(|a| a.strip_prefix("--type=")).unwrap_or("other").to_string()
        };
        *by.entry(kind).or_insert(0.0) += secs;
    }
    by
}
