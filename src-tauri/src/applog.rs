//! Why the app relaunched, or the host restarted: one line each, in
//! `~/Library/Logs/Kehikot/app.log`, beside the host's own log.
//!
//! An investigation into lost agent doors (Jalez/kehikko#748) found three
//! SIGTERMs in the host's log and nothing anywhere saying whether each was a
//! quit, an app update, a host update or a crash. Each is said here now, as it
//! happens. Only the reason and a few plain words: never a path of the
//! person's, a project, or anything a page said.

use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

/// Why, in the log's own words. The first word of each line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// The app started (`relaunched` when a copy of it asked).
    Launch,
    /// The person quit, or the system ended the app.
    Quit,
    /// The app relaunches to run a newer release of itself.
    AppUpdate,
    /// The host asked to be restarted (its update pulled code its server needs
    /// a restart for): only the host restarts.
    HostUpdate,
    /// The host stopped on its own and is started again.
    Crash,
    /// The host kept stopping; the person was asked.
    GaveUp,
    /// What the public port could not be held for, and how the app went on.
    Front,
}

impl Why {
    pub fn word(self) -> &'static str {
        match self {
            Why::Launch => "launch",
            Why::Quit => "quit",
            Why::AppUpdate => "app-update",
            Why::HostUpdate => "host-update",
            Why::Crash => "crash",
            Why::GaveUp => "gave-up",
            Why::Front => "front",
        }
    }
}

/// Past this the log is moved to `app.log.1` and begun again.
const MOST_BYTES: u64 = 512 * 1024;

static WRITING: Mutex<()> = Mutex::new(());

/// The log's place: `$KEHIKOT_LOGS_DIR` (as the host reads it), else `~/Library/Logs/Kehikot`.
pub fn path() -> Option<PathBuf> {
    let dir = match std::env::var_os("KEHIKOT_LOGS_DIR") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => PathBuf::from(std::env::var_os("HOME")?).join("Library/Logs/Kehikot"),
    };
    Some(dir.join("app.log"))
}

/// One line: the time (UTC, as the host's log writes it), the reason, the words. Pure.
pub fn line(at: std::time::SystemTime, why: Why, words: &str) -> String {
    let secs = at.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let flat: String = words.chars().map(|c| if c.is_control() { ' ' } else { c }).take(300).collect();
    format!("{} {:<11} {}", iso(secs), why.word(), flat.trim()).trim_end().to_string() + "\n"
}

/// Seconds since the epoch as `YYYY-MM-DDTHH:MM:SSZ`, without a date crate.
fn iso(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rest = secs % 86_400;
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rest / 3600, rest % 3600 / 60, rest % 60)
}

/// Say it. Never fails the app: a log that cannot be written is said on stderr once more and left.
pub fn say(why: Why, words: &str) {
    let text = line(std::time::SystemTime::now(), why, words);
    eprint!("kehikko-desktop: {text}");
    let Some(file) = path() else { return };
    let _held = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if std::fs::metadata(&file).map(|m| m.len() > MOST_BYTES).unwrap_or(false) {
        let _ = std::fs::rename(&file, file.with_extension("log.1"));
    }
    if let Ok(mut out) = std::fs::OpenOptions::new().create(true).append(true).open(&file) {
        let _ = out.write_all(text.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn a_line_says_when_why_and_plain_words() {
        let at = UNIX_EPOCH + Duration::from_secs(1_796_930_461); // 2026-12-10T19:21:01Z
        assert_eq!(line(at, Why::HostUpdate, "the host asked\nto restart"), "2026-12-10T19:21:01Z host-update the host asked to restart\n");
        assert_eq!(line(UNIX_EPOCH, Why::Quit, ""), "1970-01-01T00:00:00Z quit\n");
    }

    #[test]
    fn leap_days_and_year_ends() {
        assert_eq!(iso(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(iso(1_735_689_599), "2024-12-31T23:59:59Z");
    }
}
