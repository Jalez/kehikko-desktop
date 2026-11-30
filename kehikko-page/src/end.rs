//! How it ends: one line on stdout for the host, one word on stderr when it is a failure, and an
//! exit code.
//!
//! There is no orderly teardown. The window, the web view and the page's processes all go when
//! this process goes: WebKit's web process ends itself from a background queue when the process
//! that owns it is gone, also while its main thread is looping. Closing politely would mean
//! waiting for a page that may never answer.

use crate::message::Refused;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    /// The window was closed, or whoever started it said stop, let go or died.
    Closed,
    Message(Refused),
    /// A protection could not be set, or did not read back as set. Nothing was opened.
    Protection(&'static str),
    /// Not macOS, or older than 13.
    Unavailable,
    /// The page did not load, or its process stopped.
    Page(&'static str),
    /// It was given arguments.
    Usage,
    /// A fault of its own.
    Internal,
}

impl End {
    pub fn code(&self) -> i32 {
        match self {
            End::Closed => 0,
            End::Message(_) => 2,
            End::Protection(_) => 3,
            End::Unavailable => 4,
            End::Page(_) => 5,
            End::Usage => 64,
            End::Internal => 70,
        }
    }

    /// The last line on stdout.
    pub fn line(&self) -> String {
        match self {
            End::Closed => "closed".into(),
            End::Message(why) => format!("failed: the message was {}", why.word()),
            End::Protection(what) => format!("failed: could not set {what}"),
            End::Unavailable => "failed: not available".into(),
            End::Page(why) => format!("failed: {why}"),
            End::Usage => "failed: it takes no arguments".into(),
            End::Internal => "failed: internal fault".into(),
        }
    }

    /// The word on stderr, for a failure.
    pub fn word(&self) -> Option<&'static str> {
        match self {
            End::Closed => None,
            End::Message(why) => Some(why.word()),
            End::Protection(_) => Some("unprotected"),
            End::Unavailable => Some("not available"),
            End::Page(_) => Some("page"),
            End::Usage => Some("usage"),
            End::Internal => Some("internal"),
        }
    }
}

/// How long ending may take, in seconds, before the kernel ends it (see `finish`).
pub const GRACE: u32 = 2;

static ENDING: AtomicBool = AtomicBool::new(false);
/// The folder the rule list was compiled in, taken away on the way out.
pub static SCRATCH: OnceLock<PathBuf> = OnceLock::new();

/// Say `ready`: the page is in the window. Not being able to say it is not a failure here; the
/// end of stdin is what says that nobody is listening any more.
pub fn say_ready() {
    if !ENDING.load(Ordering::SeqCst) {
        say("ready");
    }
}

fn say(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(format!("{line}\n").as_bytes());
    let _ = out.flush();
}

/// End, from any thread, once. The first reason given is the one said.
///
/// The watchdog is the kernel's: an alarm armed before anything that could block (a full pipe,
/// a slow disk). Its default action ends the process whatever its threads are doing, so nothing
/// the page or WebKit does can keep this alive once it has been told to end.
pub fn finish(end: End) -> ! {
    if ENDING.swap(true, Ordering::SeqCst) {
        loop {
            std::thread::park();
        }
    }
    arm_alarm();
    say(&end.line());
    if let Some(word) = end.word() {
        let _ = std::io::stderr().write_all(format!("{word}\n").as_bytes());
    }
    if let Some(dir) = SCRATCH.get() {
        let _ = std::fs::remove_dir_all(dir);
    }
    leave(end.code())
}

/// The alarm's default action, whatever the parent left: ignored signals and blocked masks are
/// inherited through exec.
#[cfg(target_os = "macos")]
pub fn reset_alarm() {
    unsafe {
        libc::signal(libc::SIGALRM, libc::SIG_DFL);
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGALRM);
        libc::pthread_sigmask(libc::SIG_UNBLOCK, &set, std::ptr::null_mut());
    }
}

#[cfg(target_os = "macos")]
fn arm_alarm() {
    unsafe {
        libc::alarm(GRACE);
    }
}

#[cfg(not(target_os = "macos"))]
fn arm_alarm() {}

/// `_exit`, not `exit`: handlers AppKit or WebKit registered do not get to run.
#[cfg(target_os = "macos")]
fn leave(code: i32) -> ! {
    unsafe { libc::_exit(code) }
}

#[cfg(not(target_os = "macos"))]
fn leave(code: i32) -> ! {
    std::process::exit(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [End; 7] = [
        End::Closed,
        End::Message(Refused::Malformed),
        End::Protection("the rule list"),
        End::Unavailable,
        End::Page("the page stopped"),
        End::Usage,
        End::Internal,
    ];

    #[test]
    fn only_closed_is_a_success() {
        for end in ALL {
            assert_eq!(end.code() == 0, end == End::Closed);
            assert_eq!(end.word().is_none(), end == End::Closed);
            assert_eq!(end.line() == "closed", end == End::Closed);
            assert_eq!(end.line().starts_with("failed: "), end != End::Closed);
        }
    }

    #[test]
    fn every_line_is_one_line_and_every_code_its_own() {
        for end in ALL {
            assert!(!end.line().contains('\n'));
        }
        let mut codes: Vec<_> = ALL.iter().map(End::code).collect();
        codes.sort();
        codes.dedup();
        assert_eq!(codes.len(), ALL.len());
    }

    #[test]
    fn says_not_available_as_the_host_reads_it() {
        assert_eq!(End::Unavailable.line(), "failed: not available");
        assert_eq!(End::Unavailable.word(), Some("not available"));
        assert_eq!(End::Protection("X").line(), "failed: could not set X");
    }
}
