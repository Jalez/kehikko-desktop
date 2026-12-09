//! Waiting for a file to appear, told by the kernel instead of looking.
//!
//! The host asks for an app restart by writing `host::restart_file()`. The shell
//! used to look for that file every 500 ms for the life of the app: two wake-ups
//! a second, on battery, for something that happens after an update. Now it asks
//! macOS to wake it when the file's directory changes (`kqueue`, `EVFILT_VNODE`
//! on the directory, `NOTE_WRITE`: an entry was added, removed or renamed) and
//! looks only then. While nothing happens it costs nothing.
//!
//! One mechanism for every host: the bundled host and a checkout's both write
//! the same file, so neither needs a second way to ask. (A line on the bundled
//! host's stdout was weighed and left: a checkout's server is a grandchild whose
//! stdout the shell never sees, so the file would have stayed anyway — two
//! channels for one request.)
//!
//! The file is looked for right after the watch is armed, so one written before
//! the watch started, or between two wake-ups, is never missed. If the directory
//! itself is removed or renamed, the watch is armed again on the new one. Where
//! `kqueue` is not available (another platform), or arming it fails, the old
//! 500 ms look is the fallback.

use std::path::Path;
use std::time::Duration;

/// How often to look when the kernel cannot be asked.
const FALLBACK: Duration = Duration::from_millis(500);

/// Block until `file` exists.
pub fn until_exists(file: &Path) {
    #[cfg(target_os = "macos")]
    {
        if kqueue::until_exists(file).is_ok() {
            return;
        }
        eprintln!(
            "kehikko-desktop: could not watch {} for changes; looking twice a second instead",
            file.display()
        );
    }
    while !file.exists() {
        std::thread::sleep(FALLBACK);
    }
}

#[cfg(target_os = "macos")]
mod kqueue {
    use std::ffi::CString;
    use std::io;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    /// A file descriptor closed when dropped.
    struct Fd(libc::c_int);

    impl Drop for Fd {
        fn drop(&mut self) {
            unsafe {
                libc::close(self.0);
            }
        }
    }

    fn check(n: libc::c_int) -> io::Result<libc::c_int> {
        if n < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(n)
        }
    }

    /// Arm a watch on `dir` in a new kqueue: (queue, directory).
    fn arm(dir: &Path) -> io::Result<(Fd, Fd)> {
        std::fs::create_dir_all(dir)?;
        let path =
            CString::new(dir.as_os_str().as_bytes()).map_err(|_| io::ErrorKind::InvalidInput)?;
        let watched = Fd(check(unsafe {
            libc::open(path.as_ptr(), libc::O_EVTONLY)
        })?);
        let queue = Fd(check(unsafe { libc::kqueue() })?);
        let mut change: libc::kevent = unsafe { std::mem::zeroed() };
        change.ident = watched.0 as libc::uintptr_t;
        change.filter = libc::EVFILT_VNODE;
        change.flags = libc::EV_ADD | libc::EV_CLEAR;
        change.fflags = libc::NOTE_WRITE | libc::NOTE_DELETE | libc::NOTE_RENAME;
        check(unsafe {
            libc::kevent(
                queue.0,
                &change,
                1,
                std::ptr::null_mut(),
                0,
                std::ptr::null(),
            )
        })?;
        Ok((queue, watched))
    }

    pub fn until_exists(file: &Path) -> io::Result<()> {
        let dir = file.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let (mut queue, mut _watched) = arm(dir)?;
        loop {
            // After arming, so nothing written in between is missed.
            if file.exists() {
                return Ok(());
            }
            let mut event: libc::kevent = unsafe { std::mem::zeroed() };
            let n = unsafe {
                libc::kevent(
                    queue.0,
                    std::ptr::null(),
                    0,
                    &mut event,
                    1,
                    std::ptr::null(),
                )
            };
            if n < 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(error);
            }
            if n > 0 && event.fflags & (libc::NOTE_DELETE | libc::NOTE_RENAME) != 0 {
                // The directory went away or moved: watch the one at the path now.
                (queue, _watched) = arm(dir)?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Instant;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("kehikko-filewatch-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn waiter(file: std::path::PathBuf) -> mpsc::Receiver<()> {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            until_exists(&file);
            let _ = tx.send(());
        });
        rx
    }

    #[test]
    fn wakes_when_the_file_is_written_and_not_before() {
        let dir = scratch("written");
        let file = dir.join("restart-request");
        let woke = waiter(file.clone());
        // Not there yet: still waiting.
        assert!(woke.recv_timeout(Duration::from_millis(150)).is_err());
        let wrote = Instant::now();
        std::fs::write(&file, "now").unwrap();
        woke.recv_timeout(Duration::from_secs(5))
            .expect("woken by the write");
        // Told, not found by a 500 ms look.
        assert!(
            wrote.elapsed() < Duration::from_millis(400),
            "took {:?}",
            wrote.elapsed()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_already_there_returns_at_once() {
        let dir = scratch("already");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("restart-request");
        std::fs::write(&file, "earlier").unwrap();
        let woke = waiter(file);
        woke.recv_timeout(Duration::from_secs(2))
            .expect("already there");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn another_file_in_the_folder_does_not_count() {
        let dir = scratch("other");
        let file = dir.join("restart-request");
        let woke = waiter(file.clone());
        std::thread::sleep(Duration::from_millis(100));
        std::fs::write(dir.join("config.json"), "{}").unwrap();
        assert!(woke.recv_timeout(Duration::from_millis(300)).is_err());
        std::fs::write(&file, "now").unwrap();
        woke.recv_timeout(Duration::from_secs(5))
            .expect("woken by the right file");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_removed_and_made_again_is_still_watched() {
        let dir = scratch("remade");
        let file = dir.join("restart-request");
        let woke = waiter(file.clone());
        std::thread::sleep(Duration::from_millis(100));
        std::fs::remove_dir_all(&dir).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        std::fs::create_dir_all(&dir).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        std::fs::write(&file, "now").unwrap();
        woke.recv_timeout(Duration::from_secs(5))
            .expect("woken in the new folder");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The restart watch is told, never a timer.
    #[test]
    fn the_restart_watch_does_not_poll() {
        let lib = include_str!("lib.rs");
        let watch = &lib[lib
            .find("fn watch_for_restart(")
            .expect("watch_for_restart")..];
        let watch = &watch[..watch.find("\n}\n").expect("end")];
        assert!(watch.contains("filewatch::until_exists"));
        assert!(!watch.contains("sleep("), "watch_for_restart sleeps again");
    }
}
