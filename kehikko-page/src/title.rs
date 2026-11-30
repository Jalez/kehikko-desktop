//! The window's title: `Prototype: <title> — not Kehikot`.
//!
//! The title bar is the one place that says what this window is, so nothing in the middle of it
//! may hide the words around it: no control characters, nothing that turns the text around
//! (bidi), nothing invisible or without width, no private-use glyphs (Apple's logo is one), and
//! short enough that the end stays in view at the window's narrowest (`window.rs`). A page's own
//! `<title>` never reaches it.

pub const BEFORE: &str = "Prototype: ";
pub const AFTER: &str = " — not Kehikot";
/// What a page without a usable title is called.
pub const NAMELESS: &str = "Untitled";
/// How much of the title is shown, in columns: a wide character (CJK, emoji) is two.
pub const COLUMNS: usize = 40;

pub fn window_title(title: &str) -> String {
    format!("{BEFORE}{}{AFTER}", clean(title))
}

pub fn clean(title: &str) -> String {
    let mut out = String::new();
    let mut columns = 0;
    let mut marks = 0;
    let mut space = false;
    let mut cut = false;
    for c in title.chars() {
        // A line break, a tab and any other space is one space, and never at the ends.
        if c.is_whitespace() {
            space = !out.is_empty();
            continue;
        }
        if hidden(c) {
            continue;
        }
        // Accents, but not a tower of them.
        if combining(c) {
            marks += 1;
            if marks <= 2 && !out.is_empty() && !space {
                out.push(c);
            }
            continue;
        }
        marks = 0;
        let wide = columns_of(c) + usize::from(space);
        if columns + wide > COLUMNS {
            cut = true;
            break;
        }
        if space {
            out.push(' ');
            space = false;
        }
        out.push(c);
        columns += wide;
    }
    if cut {
        out.push('…');
    }
    if out.is_empty() {
        out.push_str(NAMELESS);
    }
    out
}

/// Characters that are never shown in the title.
fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(
            c as u32,
            0x00AD                  // soft hyphen
            | 0x034F                // combining grapheme joiner
            | 0x061C                // Arabic letter mark
            | 0x115F..=0x1160 | 0x3164 | 0xFFA0 // Hangul fillers
            | 0x17B4..=0x17B5 | 0x180B..=0x180F // invisible Khmer vowels, Mongolian selectors
            | 0x200B..=0x200F       // zero width, left-to-right and right-to-left marks
            | 0x2028..=0x202E       // line and paragraph separators, bidi embeddings and overrides
            | 0x2060..=0x206F       // word joiner, invisible operators, bidi isolates
            | 0x2800                // an empty braille cell
            | 0x2E3A..=0x2E3B       // dashes two and three letters long
            | 0xD800..=0xF8FF       // private use (a char is never a surrogate)
            | 0xFDFA..=0xFDFD       // whole phrases in one glyph
            | 0xFE00..=0xFE0F       // variation selectors
            | 0xFEFF                // byte order mark
            | 0xFFF0..=0xFFFF       // specials
            | 0x12000..=0x1254F     // cuneiform: single signs as wide as a word
            | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A // invisible format controls
            | 0xE0000..=0x10FFFF    // tags, selectors, private use
        )
}

/// Combining marks, which add no width of their own.
fn combining(c: char) -> bool {
    matches!(
        c as u32,
        0x0300..=0x036F | 0x0483..=0x0489 | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F
    )
}

fn columns_of(c: char) -> usize {
    if (c as u32) < 0x1100 {
        1
    } else {
        2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_it_is_around_the_title() {
        assert_eq!(
            window_title("Checkout, second try"),
            "Prototype: Checkout, second try — not Kehikot"
        );
    }

    #[test]
    fn keeps_ordinary_text() {
        for t in [
            "Näkymä – v2",
            "予定表",
            "Цена (€)",
            "a/b & <c>",
            "e\u{301}te\u{301}",
        ] {
            assert_eq!(clean(t), t);
        }
    }

    #[test]
    fn an_empty_title_has_a_name() {
        for t in [
            "",
            "   ",
            "\n\t",
            "\u{200b}\u{202e}",
            "\u{f8ff}",
            "\u{301}\u{301}",
        ] {
            assert_eq!(clean(t), NAMELESS, "{t:?}");
        }
    }

    #[test]
    fn control_characters_are_gone_and_spaces_are_one() {
        assert_eq!(clean("a\u{0}\u{7}\u{1b}b\u{7f}\u{85}c"), "ab c");
        assert_eq!(clean("  a \r\n\t b\u{2003}\u{a0}c  "), "a b c");
        assert_eq!(clean("a\u{2028}b\u{2029}c"), "a b c");
    }

    #[test]
    fn nothing_turns_the_text_around() {
        for code in (0x202A..=0x202E)
            .chain(0x2066..=0x2069)
            .chain([0x200E, 0x200F, 0x061C])
        {
            let c = char::from_u32(code).unwrap();
            assert_eq!(clean(&format!("a{c}b")), "ab", "U+{code:04X}");
        }
    }

    #[test]
    fn nothing_invisible_or_private_is_kept() {
        for code in [
            0xAD, 0x200B, 0x200C, 0x200D, 0x2060, 0xFEFF, 0xE000, 0xF8FF, 0xFE0F, 0xE0041,
            0x100000, 0x3164, 0x2800, 0xFDFD, 0x12219,
        ] {
            let c = char::from_u32(code).unwrap();
            assert_eq!(clean(&format!("a{c}b")), "ab", "U+{code:04X}");
        }
    }

    #[test]
    fn a_long_title_is_cut_and_the_end_stays() {
        let long = "x".repeat(5000);
        let title = window_title(&long);
        assert_eq!(
            title,
            format!("Prototype: {}… — not Kehikot", "x".repeat(COLUMNS))
        );
        assert_eq!(clean(&"x".repeat(COLUMNS)), "x".repeat(COLUMNS));
        assert_eq!(
            clean(&"漢".repeat(500)),
            format!("{}…", "漢".repeat(COLUMNS / 2))
        );
        assert_eq!(clean(&"🙂".repeat(500)).chars().count(), COLUMNS / 2 + 1);
    }

    #[test]
    fn spaces_count_and_marks_do_not_pile_up() {
        let spread = "a ".repeat(500);
        assert!(clean(&spread).chars().count() <= COLUMNS + 1);
        let tower = format!("a{}b", "\u{300}".repeat(400));
        assert_eq!(clean(&tower), "a\u{300}\u{300}b");
    }

    #[test]
    fn it_is_never_only_another_windows_name() {
        for t in [
            "Kehikot",
            "Kehikot\n\n\n",
            "\u{202e}tokiheK",
            "Kehikot — not Prototype",
        ] {
            let title = window_title(t);
            assert!(
                title.starts_with(BEFORE) && title.ends_with(AFTER),
                "{title}"
            );
        }
    }
}
