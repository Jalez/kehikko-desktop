//! `kehikko-page` shows ONE page, given on stdin, in a window of its own.
//!
//! Kehikot's host starts it, holds its pid and stops it. The page is somebody's prototype: code
//! nobody has read, which may loop for ever, and which must reach nothing. So it runs in a
//! process of its own, with no Tauri, no bridge, no network code, no arguments and no files: the
//! bytes arrive on stdin, are served to the web view once, and every way out of the page is
//! closed before it is loaded.
//!
//! If one of those protections cannot be set, or does not read back as set, nothing opens.
//!
//! - `message`: what arrives on stdin, and what does not count as a message.
//! - `title`: the window's fixed title.
//! - `policy`: the address, the response headers, the rule list.
//! - `decide`: every yes-or-no the window makes, as plain functions.
//! - `end`: how it ends, what it says then, and its exit codes.
//! - `watch` (macOS): the parent, the signals, the deadlines.
//! - `window` (macOS): AppKit and WebKit. The only module with `unsafe` Objective-C in it.

pub mod decide;
pub mod end;
pub mod message;
pub mod policy;
pub mod title;

#[cfg(target_os = "macos")]
mod watch;
#[cfg(target_os = "macos")]
mod window;

#[cfg(not(target_os = "macos"))]
pub fn main() {
    end::finish(end::End::Unavailable)
}

#[cfg(target_os = "macos")]
pub fn main() {
    use end::{finish, End};

    end::reset_alarm();
    // A panic anywhere is a window that closes, in words the host can read.
    std::panic::set_hook(Box::new(|_| finish(End::Internal)));

    // Everything it needs comes on stdin. An argument is a mistake, and a page in `ps` would be
    // a page every process on the machine can read.
    if std::env::args_os().len() > 1 {
        finish(End::Usage);
    }
    // Before the message: a helper nobody is waiting for must not outlive whoever started it.
    if let Err(why) = watch::start() {
        finish(End::Protection(why));
    }
    // Before any window exists to open.
    if !window::available() {
        finish(End::Unavailable);
    }

    let mut stdin = watch::stdin();
    let message = match message::read(&mut stdin) {
        Ok(message) => message,
        Err(e) => finish(End::Message(e)),
    };
    watch::message_read();
    watch::control(stdin);

    window::run(message)
}
