//! What arrives on stdin: one line saying how long the title and the page are, then exactly
//! that many bytes of each.
//!
//! ```text
//! kehikko-page 1 <title bytes> <html bytes>\n<title><html>
//! ```
//!
//! Lengths first, so nothing has to be escaped, nothing is guessed at and nothing is read that
//! was not announced. After it, stdin stays open as the control channel: the line `stop`, or the
//! end of stdin, closes the window. Anything else there is malformed, and closes it too.

use std::io::{BufRead, Read};

/// The word the header line starts with, and the version of this format.
pub const MAGIC: &str = "kehikko-page";
pub const VERSION: &str = "1";
/// The largest page, in bytes (5 MB).
pub const MAX_HTML: usize = 5 * 1024 * 1024;
/// The largest title as sent. What is shown of it is cut much shorter (`title.rs`).
pub const MAX_TITLE: usize = 1024;
/// The longest header line, newline included. The largest valid one is far below.
pub const MAX_HEADER: usize = 64;

#[derive(Debug, PartialEq, Eq)]
pub struct Message {
    pub title: String,
    pub html: Vec<u8>,
}

/// Why it is not a message. Each is one word, for stderr.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// Not the header line this reads, or unknown bytes after the page.
    Malformed,
    /// The page or the title is over its limit. Said from the header; the bytes are not read.
    TooBig,
    /// No page.
    Empty,
    /// The title or the page is not UTF-8.
    NotText,
    /// stdin ended before everything announced had arrived.
    CutShort,
    /// It did not all arrive in time.
    TimedOut,
}

impl Refused {
    pub fn word(self) -> &'static str {
        match self {
            Refused::Malformed => "malformed",
            Refused::TooBig => "too-big",
            Refused::Empty => "empty",
            Refused::NotText => "not-text",
            Refused::CutShort => "cut-short",
            Refused::TimedOut => "timed-out",
        }
    }
}

/// The lengths in a header line (without its newline). Strict: single spaces, plain decimal
/// digits, nothing before or after.
pub fn header(line: &[u8]) -> Result<(usize, usize), Refused> {
    let line = std::str::from_utf8(line).map_err(|_| Refused::Malformed)?;
    let mut parts = line.split(' ');
    if parts.next() != Some(MAGIC) || parts.next() != Some(VERSION) {
        return Err(Refused::Malformed);
    }
    let title = length(parts.next())?;
    let html = length(parts.next())?;
    if parts.next().is_some() {
        return Err(Refused::Malformed);
    }
    if title > MAX_TITLE || html > MAX_HTML {
        return Err(Refused::TooBig);
    }
    if html == 0 {
        return Err(Refused::Empty);
    }
    Ok((title, html))
}

fn length(part: Option<&str>) -> Result<usize, Refused> {
    let part = part.ok_or(Refused::Malformed)?;
    if part.is_empty() || part.len() > 12 || !part.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Refused::Malformed);
    }
    if part.len() > 1 && part.starts_with('0') {
        return Err(Refused::Malformed);
    }
    part.parse().map_err(|_| Refused::Malformed)
}

/// Read one message. Never takes more than `MAX_HEADER` bytes to find the header, nor more than
/// the header announced after it; nothing is allocated for a length that is over the limit.
pub fn read(from: &mut impl BufRead) -> Result<Message, Refused> {
    let mut line = Vec::with_capacity(MAX_HEADER);
    from.by_ref()
        .take(MAX_HEADER as u64)
        .read_until(b'\n', &mut line)
        .map_err(|_| Refused::CutShort)?;
    if line.last() != Some(&b'\n') {
        return Err(if line.len() < MAX_HEADER {
            Refused::CutShort
        } else {
            Refused::Malformed
        });
    }
    line.pop();
    let (title, html) = header(&line)?;
    let title = exactly(from, title)?;
    let html = exactly(from, html)?;
    let title = String::from_utf8(title).map_err(|_| Refused::NotText)?;
    if std::str::from_utf8(&html).is_err() {
        return Err(Refused::NotText);
    }
    Ok(Message { title, html })
}

fn exactly(from: &mut impl BufRead, n: usize) -> Result<Vec<u8>, Refused> {
    let mut out = vec![0; n];
    from.read_exact(&mut out).map_err(|_| Refused::CutShort)?;
    Ok(out)
}

/// What came after the message.
#[derive(Debug, PartialEq, Eq)]
pub enum Control {
    /// The line `stop`.
    Stop,
    /// stdin was closed: whoever held it is gone, or has let go.
    Closed,
    /// Anything else.
    Unknown,
}

/// Wait for the one thing that may follow a message. Every answer ends the program.
pub fn control(from: &mut impl BufRead) -> Control {
    let mut line = Vec::with_capacity(MAX_HEADER);
    match from
        .by_ref()
        .take(MAX_HEADER as u64)
        .read_until(b'\n', &mut line)
    {
        Err(_) | Ok(0) => Control::Closed,
        Ok(_) if line == b"stop\n" || line == b"stop" => Control::Stop,
        Ok(_) => Control::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn said(text: &str) -> Result<Message, Refused> {
        read(&mut Cursor::new(text.as_bytes().to_vec()))
    }

    #[test]
    fn reads_a_title_and_a_page() {
        let m = said("kehikko-page 1 5 11\nHello<p>there</p>").unwrap();
        assert_eq!(m.title, "Hello");
        assert_eq!(m.html, b"<p>there</p"); // exactly what was announced
    }

    #[test]
    fn lengths_are_bytes_and_text_may_hold_anything() {
        let title = "Näkymä 🙂";
        let html = "<p>a\nb\r\n\"c\"</p>\u{0}ö";
        let m = said(&format!(
            "kehikko-page 1 {} {}\n{title}{html}",
            title.len(),
            html.len()
        ))
        .unwrap();
        assert_eq!(m.title, title);
        assert_eq!(m.html, html.as_bytes());
    }

    #[test]
    fn a_title_may_be_empty_and_a_page_may_not() {
        assert_eq!(said("kehikko-page 1 0 1\nx").unwrap().title, "");
        assert_eq!(said("kehikko-page 1 3 0\nabc"), Err(Refused::Empty));
    }

    #[test]
    fn anything_else_is_malformed() {
        for text in [
            "\n",
            "{\"title\":\"x\",\"html\":\"y\"}\n",
            "kehikko-page 2 1 1\nab",
            "kehikko-pages 1 1 1\nab",
            "kehikko-page 1 1\nab",
            "kehikko-page 1 1 1 1\nab",
            "kehikko-page  1 1 1\nab",
            " kehikko-page 1 1 1\nab",
            "kehikko-page 1 1 1 \nab",
            "kehikko-page 1 1 1\r\nab",
            "kehikko-page 1 -1 1\nab",
            "kehikko-page 1 +1 1\nab",
            "kehikko-page 1 1 0x1\nab",
            "kehikko-page 1 01 1\nab",
            "kehikko-page 1 1 1e3\nab",
            "kehikko-page 1 ١ 1\nab",
            "kehikko-page 1 1 99999999999999999999\nab",
        ] {
            assert_eq!(said(text), Err(Refused::Malformed), "{text:?}");
        }
        let long = format!("{}\n", "k".repeat(MAX_HEADER * 2));
        assert_eq!(said(&long), Err(Refused::Malformed));
        assert_eq!(
            read(&mut Cursor::new(b"kehikko-page 1 \xff 1\nab".to_vec())),
            Err(Refused::Malformed)
        );
    }

    #[test]
    fn over_the_limit_is_said_from_the_header_alone() {
        let at = format!("kehikko-page 1 0 {MAX_HTML}");
        assert_eq!(header(at.as_bytes()), Ok((0, MAX_HTML)));
        let over = format!("kehikko-page 1 0 {}\n", MAX_HTML + 1);
        assert_eq!(said(&over), Err(Refused::TooBig));
        let title = format!("kehikko-page 1 {} 1\n", MAX_TITLE + 1);
        assert_eq!(said(&title), Err(Refused::TooBig));
        assert_eq!(
            said("kehikko-page 1 1 999999999999\n"),
            Err(Refused::TooBig)
        );
    }

    #[test]
    fn the_largest_page_is_read_whole() {
        let mut bytes = format!("kehikko-page 1 1 {MAX_HTML}\nt").into_bytes();
        bytes.resize(bytes.len() + MAX_HTML, b'x');
        assert_eq!(read(&mut Cursor::new(bytes)).unwrap().html.len(), MAX_HTML);
    }

    #[test]
    fn a_header_at_its_longest_fits() {
        let longest = format!("{MAGIC} {VERSION} 999999999999 999999999999\n");
        assert!(longest.len() < MAX_HEADER);
    }

    #[test]
    fn ending_early_is_cut_short() {
        assert_eq!(said(""), Err(Refused::CutShort));
        assert_eq!(said("kehikko-page 1 5 5"), Err(Refused::CutShort));
        assert_eq!(said("kehikko-page 1 5 5\nHel"), Err(Refused::CutShort));
        assert_eq!(said("kehikko-page 1 5 5\nHello<p>"), Err(Refused::CutShort));
    }

    #[test]
    fn both_have_to_be_text() {
        let read = |bytes: &[u8]| super::read(&mut Cursor::new(bytes.to_vec()));
        assert_eq!(read(b"kehikko-page 1 1 1\n\xffx"), Err(Refused::NotText));
        assert_eq!(read(b"kehikko-page 1 1 1\nx\xff"), Err(Refused::NotText));
    }

    #[test]
    fn what_follows_the_message_is_left_for_the_control_channel() {
        let mut from = Cursor::new(b"kehikko-page 1 1 1\nabstop\n".to_vec());
        read(&mut from).unwrap();
        assert_eq!(control(&mut from), Control::Stop);
    }

    #[test]
    fn the_control_channel_knows_one_word() {
        let said = |b: &[u8]| control(&mut Cursor::new(b.to_vec()));
        assert_eq!(said(b"stop\n"), Control::Stop);
        assert_eq!(said(b"stop"), Control::Stop);
        assert_eq!(said(b""), Control::Closed);
        assert_eq!(said(b"stop now\n"), Control::Unknown);
        assert_eq!(said(b"kehikko-page 1 1 1\n"), Control::Unknown);
        assert_eq!(said(&[b'x'; 4096]), Control::Unknown);
    }
}
