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

/// The item's id, its words, and the chord as `muda` spells it: the letter N of
/// the person's layout (the host's own listener goes by the key's place).
const NEXT_ID: &str = "next";
const NEXT_LABEL: &str = "Next that needs me";
const NEXT_CHORD: &str = "Alt+Shift+N";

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

/// Tauri's default menu with Go in it.
pub fn build(app: &tauri::AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{Menu, MenuItem, Submenu};

    let menu = Menu::default(app)?;
    let next = MenuItem::with_id(app, NEXT_ID, NEXT_LABEL, true, Some(NEXT_CHORD))?;
    let go = Submenu::with_items(app, "Go", true, &[&next])?;
    let items = menu.items()?;
    menu.insert(&go, place(items.iter().map(|item| item.id().as_ref())))?;
    Ok(menu)
}

/// A press of a menu item, by mouse or by its key.
pub fn pressed(app: &tauri::AppHandle, id: &str) {
    use tauri::Manager;

    if let Some(window) = app.get_webview_window("main") {
        if tells(id, window.is_focused().unwrap_or(false)) {
            let _ = window.eval(NEXT_SCRIPT);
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

    /// The chord as `muda` reads it: an unreadable one would stop the app from starting.
    #[test]
    fn the_chord_is_option_shift_n() {
        use muda::accelerator::{Accelerator, Code, Modifiers};

        let chord: Accelerator = NEXT_CHORD.parse().expect("a chord muda reads");
        assert!(chord.matches(Modifiers::ALT | Modifiers::SHIFT, Code::KeyN));
    }
}
