//! What ends it from outside the window: whoever started it dying, letting go of stdin or saying
//! `stop`; a signal; and deadlines for the message and for the page to come up. All of it runs on
//! threads of its own, so a main thread the page keeps busy does not keep the window alive.

use crate::end::{finish, End};
use crate::message::{self, Control, Refused};
use std::fs::File;
use std::io::BufReader;
use std::os::fd::FromRawFd;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

/// How long the whole message may take to arrive, and how long the page may take from then to
/// being in the window.
const MESSAGE: Duration = Duration::from_secs(10);
const OPENING: Duration = Duration::from_secs(20);

/// How far it has come: waiting for the message, opening, open.
static STAGE: AtomicU8 = AtomicU8::new(0);

pub fn message_read() {
    STAGE.store(1, Ordering::SeqCst);
}

pub fn opened() {
    STAGE.store(2, Ordering::SeqCst);
}

/// stdin as a file rather than through `std::io::stdin`, so the control thread can take it over
/// with whatever it has already buffered.
pub fn stdin() -> BufReader<File> {
    BufReader::new(unsafe { File::from_raw_fd(0) })
}

/// Watch the parent and the signals, and start the clock.
pub fn start() -> Result<(), &'static str> {
    let parent = unsafe { libc::getppid() };
    if parent <= 1 {
        // Started by nobody who could stop it, or by somebody already gone.
        finish(End::Closed);
    }
    let queue = unsafe { libc::kqueue() };
    if queue < 0 {
        return Err("the watch on the parent");
    }
    let mut watched = vec![event(parent as usize, libc::EVFILT_PROC, libc::NOTE_EXIT)];
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        // Ignored as a signal and still seen by the queue; the default action would end it
        // without a word, and leave the rule list's folder behind.
        unsafe { libc::signal(signal, libc::SIG_IGN) };
        watched.push(event(signal as usize, libc::EVFILT_SIGNAL, 0));
    }
    let set = unsafe {
        libc::kevent(
            queue,
            watched.as_ptr(),
            watched.len() as i32,
            std::ptr::null_mut(),
            0,
            std::ptr::null(),
        )
    };
    // It may have died between the two calls, in which case there is nothing to watch.
    if unsafe { libc::getppid() } != parent {
        finish(End::Closed);
    }
    if set < 0 {
        return Err("the watch on the parent");
    }
    thread(move || loop {
        let mut seen = event(0, 0, 0);
        // Woken by the event; every two seconds it also looks for itself.
        let wait = libc::timespec {
            tv_sec: 2,
            tv_nsec: 0,
        };
        let n = unsafe { libc::kevent(queue, std::ptr::null(), 0, &mut seen, 1, &wait) };
        if n > 0 || unsafe { libc::getppid() } != parent {
            finish(End::Closed);
        }
        if n < 0 {
            std::thread::sleep(Duration::from_secs(1));
        }
    })?;
    thread(|| {
        std::thread::sleep(MESSAGE);
        if STAGE.load(Ordering::SeqCst) == 0 {
            finish(End::Message(Refused::TimedOut));
        }
        std::thread::sleep(OPENING);
        if STAGE.load(Ordering::SeqCst) < 2 {
            finish(End::Page("the page did not come up in time"));
        }
    })
}

/// Take stdin over as the control channel. Whatever comes next on it ends the program.
pub fn control(mut stdin: BufReader<File>) {
    let started = thread(move || {
        finish(match message::control(&mut stdin) {
            Control::Stop | Control::Closed => End::Closed,
            Control::Unknown => End::Message(Refused::Malformed),
        })
    });
    if let Err(why) = started {
        finish(End::Protection(why));
    }
}

fn thread(body: impl FnOnce() + Send + 'static) -> Result<(), &'static str> {
    std::thread::Builder::new()
        .spawn(body)
        .map(|_| ())
        .map_err(|_| "a watch thread")
}

fn event(ident: usize, filter: i16, fflags: u32) -> libc::kevent {
    libc::kevent {
        ident,
        filter,
        flags: libc::EV_ADD,
        fflags,
        data: 0,
        udata: std::ptr::null_mut(),
    }
}
