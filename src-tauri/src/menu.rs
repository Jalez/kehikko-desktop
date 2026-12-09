//! The app's menu bar on a Mac: Tauri's own, and one item in a menu of its own, Go.
//!
//! "Next that needs me" is the host's, and so is its chord, ⌥⇧N: the host's
//! page listens for it. A key pressed while a module's frame has the keyboard
//! never reaches that page, which is most of the time. A menu item's key does:
//!
//! - WebKit gives a key to the page first, in whichever frame has it (wry's view
//!   passes `performKeyEquivalent:` on to WKWebView, since it is not a child
//!   view). What a page handles ends there: the host's page when it has the
//!   keyboard (it prevents the default, so nothing happens twice), and a text
//!   field in any frame, where ⌥⇧N is typed as text as before.
//! - What no page handled is sent to the application again
//!   (`WebViewImpl::doneWithKeyEvent`), and reaches the menu: as a key
//!   equivalent, or from wry's parent view, which hands `keyDown:` to it.
//!
//! That is read from the sources of WebKit, wry and muda, not measured in a
//! running window.
//!
//! The item then says one word to the host's page, the window event
//! `kehikot:next` (`src/host/nextEvent.ts` in Jalez/kehikko), and the host does
//! what its chord does. No bridge, and nothing about the Inbox here. A host that
//! does not listen for it, or the waiting room, does nothing.
//!
//! Only on a Mac: elsewhere this app has no menu bar, and gets none for this.
//!
//! ## Zoom (WCAG 1.4.4, Resize text)
//!
//! View › Zoom In (⌘+), Zoom Out (⌘−) and Actual Size (⌘0), as in every Mac
//! browser. Without them the page could not be made larger at all: WKWebView
//! has no zoom of its own, and the window is the only browser this page has.
//! The steps are a browser's (`LEVELS`), from 50% to 300%, and the zoom is
//! the web view's page zoom (`set_zoom`), which reflows the page as a
//! browser's zoom does and carries over every navigation and reload.
//!
//! Through the menu, and not Tauri's `zoom_hotkeys_enabled`: on a Mac that
//! option injects a script into the top page that calls back over IPC. It
//! would need a fourth command granted to the host's origin, keeps a second
//! zoom level of its own that this menu would disagree with, and — like every
//! initialization script — never reaches a module's frame, so ⌘+ would do
//! nothing whenever a module had the keyboard. A menu item's key works from
//! any frame, for the reason "Next that needs me" does (above).

use std::sync::atomic::{AtomicUsize, Ordering};

/// The item's id, its words, and the chord as `muda` spells it: the letter N of
/// the person's layout (the host's own listener goes by the key's place).
const NEXT_ID: &str = "next";
const NEXT_LABEL: &str = "Next that needs me";
const NEXT_CHORD: &str = "Alt+Shift+N";

/// The zoom items: id, words, chord.
const ZOOM_IN: (&str, &str, &str) = ("zoom-in", "Zoom In", "CmdOrCtrl+=");
const ZOOM_OUT: (&str, &str, &str) = ("zoom-out", "Zoom Out", "CmdOrCtrl+-");
const ZOOM_RESET: (&str, &str, &str) = ("zoom-reset", "Actual Size", "CmdOrCtrl+0");

/// The zoom steps, as a browser has them.
const LEVELS: [f64; 13] = [0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0];
const ACTUAL: usize = 5;

/// Where in `LEVELS` the window is.
static LEVEL: AtomicUsize = AtomicUsize::new(ACTUAL);

/// The step a zoom item leads to from `at`, or `None` for an item that is not
/// a zoom item. Pure.
fn zoom_step(id: &str, at: usize) -> Option<usize> {
    let at = at.min(LEVELS.len() - 1);
    match id {
        x if x == ZOOM_IN.0 => Some((at + 1).min(LEVELS.len() - 1)),
        x if x == ZOOM_OUT.0 => Some(at.saturating_sub(1)),
        x if x == ZOOM_RESET.0 => Some(ACTUAL),
        _ => None,
    }
}

/// Where the zoom items go: in View when the menu has one, else a View of
/// their own before Window. Pure: `Some(i)` is the View submenu at `i`.
fn view_at<'a>(texts: impl IntoIterator<Item = &'a str>) -> Option<usize> {
    texts.into_iter().position(|t| t == "View")
}

/// What the page is told. The page is the host's, in the main frame.
const NEXT_SCRIPT: &str = "window.dispatchEvent(new Event('kehikot:next'))";

/// Whether a press of the item `id` is told to the page: this item's, and only
/// while the window is the one being used (a menu bar outlives its window's focus).
fn tells(id: &str, focused: bool) -> bool {
    id == NEXT_ID && focused
}

/// Where Go stands: before Window, as on a Mac, or last when there is no Window.
fn place<'a>(ids: impl IntoIterator<Item = &'a str>) -> usize {
    ids.into_iter()
        .take_while(|id| *id != tauri::menu::WINDOW_SUBMENU_ID)
        .count()
}

/// Tauri's default menu with Go in it, and Zoom in View.
pub fn build(app: &tauri::AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{Menu, MenuItem, PredefinedMenuItem, Submenu};

    let menu = Menu::default(app)?;
    let next = MenuItem::with_id(app, NEXT_ID, NEXT_LABEL, true, Some(NEXT_CHORD))?;
    let go = Submenu::with_items(app, "Go", true, &[&next])?;
    let items = menu.items()?;
    menu.insert(&go, place(items.iter().map(|item| item.id().as_ref())))?;

    let zoom = [ZOOM_IN, ZOOM_OUT, ZOOM_RESET]
        .into_iter()
        .map(|(id, label, chord)| MenuItem::with_id(app, id, label, true, Some(chord)))
        .collect::<tauri::Result<Vec<_>>>()?;
    let items = menu.items()?;
    let texts: Vec<String> = items
        .iter()
        .map(|item| item.as_submenu().and_then(|s| s.text().ok()).unwrap_or_default())
        .collect();
    match view_at(texts.iter().map(String::as_str)).and_then(|i| items[i].as_submenu().cloned()) {
        Some(view) => {
            view.append(&PredefinedMenuItem::separator(app)?)?;
            for item in &zoom {
                view.append(item)?;
            }
        }
        None => {
            let view = Submenu::with_items(app, "View", true, &[&zoom[0], &zoom[1], &zoom[2]])?;
            menu.insert(&view, place(items.iter().map(|item| item.id().as_ref())))?;
        }
    }
    Ok(menu)
}

/// A press of a menu item, by mouse or by its key.
pub fn pressed(app: &tauri::AppHandle, id: &str) {
    use tauri::Manager;

    if let Some(window) = app.get_webview_window("main") {
        if tells(id, window.is_focused().unwrap_or(false)) {
            let _ = window.eval(NEXT_SCRIPT);
        }
        if let Some(to) = zoom_step(id, LEVEL.load(Ordering::SeqCst)) {
            if window.set_zoom(LEVELS[to]).is_ok() {
                LEVEL.store(to, Ordering::SeqCst);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_is_told_one_event_and_nothing_else() {
        assert_eq!(NEXT_SCRIPT, "window.dispatchEvent(new Event('kehikot:next'))");
    }

    #[test]
    fn only_this_item_and_only_in_the_focused_window() {
        assert!(tells("next", true));
        assert!(!tells("next", false));
        assert!(!tells("quit", true));
    }

    #[test]
    fn go_stands_before_window_or_last() {
        let window = tauri::menu::WINDOW_SUBMENU_ID;
        assert_eq!(place(["app", "file", "edit", "view", window, "help"]), 4);
        assert_eq!(place(["app", "file"]), 2);
    }

    #[test]
    fn zoom_steps_like_a_browser_and_stops_at_the_ends() {
        assert_eq!(LEVELS[ACTUAL], 1.0);
        assert_eq!(zoom_step("zoom-in", ACTUAL), Some(ACTUAL + 1));
        assert_eq!(zoom_step("zoom-out", ACTUAL), Some(ACTUAL - 1));
        assert_eq!(zoom_step("zoom-reset", 11), Some(ACTUAL));
        assert_eq!(zoom_step("zoom-in", LEVELS.len() - 1), Some(LEVELS.len() - 1));
        assert_eq!(zoom_step("zoom-out", 0), Some(0));
        assert_eq!(zoom_step("next", ACTUAL), None);
        // 200%, the size WCAG 1.4.4 asks text to reach, is a step.
        assert!(LEVELS.contains(&2.0));
        assert!(LEVELS.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn zoom_goes_in_view() {
        assert_eq!(view_at(["", "File", "Edit", "View", "", "Help"]), Some(3));
        assert_eq!(view_at(["", "File"]), None);
    }

    #[test]
    fn the_zoom_chords_are_the_browsers() {
        use muda::accelerator::{Accelerator, Code, Modifiers};

        let read = |chord: &str| -> Accelerator { chord.parse().expect("a chord muda reads") };
        assert!(read(ZOOM_IN.2).matches(Modifiers::META, Code::Equal));
        assert!(read(ZOOM_OUT.2).matches(Modifiers::META, Code::Minus));
        assert!(read(ZOOM_RESET.2).matches(Modifiers::META, Code::Digit0));
    }

    /// The chord as `muda` reads it: an unreadable one would stop the app from starting.
    #[test]
    fn the_chord_is_option_shift_n() {
        use muda::accelerator::{Accelerator, Code, Modifiers};

        let chord: Accelerator = NEXT_CHORD.parse().expect("a chord muda reads");
        assert!(chord.matches(Modifiers::ALT | Modifiers::SHIFT, Code::KeyN));
    }
}
