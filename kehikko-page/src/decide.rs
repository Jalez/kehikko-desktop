//! Every yes-or-no the window makes, as plain functions. `window.rs` asks these and does what
//! they say; none of them touches AppKit or WebKit, so all of them are tested.

use crate::policy;

/// The oldest macOS this opens a window on: Lockdown Mode for one page is public API from 13.
pub const OLDEST_MACOS: isize = 13;

pub fn available(macos_major: isize) -> bool {
    macos_major >= OLDEST_MACOS
}

/// A navigation WebKit asks about.
#[derive(Debug, Clone)]
pub struct Navigation<'a> {
    pub url: &'a str,
    /// Whether it is for the page itself. A new window has no frame at all.
    pub main_frame: bool,
    /// Whether the page was let in already.
    pub already: bool,
    /// Whether WebKit says nothing in a page started it (`WKNavigationTypeOther`).
    pub ours: bool,
    pub download: bool,
    /// Whether Lockdown Mode reads back as on for it.
    pub lockdown: bool,
}

/// Only the first load of the page itself, with Lockdown Mode on. A link, a form, a reload, a
/// frame, a script, a fragment, a new window and a download are all no, for ever.
pub fn may_navigate(n: &Navigation) -> bool {
    n.url == policy::PAGE && n.main_frame && n.ours && n.lockdown && !n.already && !n.download
}

/// An answer WebKit received, and the headers it carries.
#[derive(Debug, Clone)]
pub struct Answer<'a> {
    pub url: &'a str,
    pub main_frame: bool,
    pub status: isize,
    pub can_show: bool,
    pub already: bool,
}

/// Whether the answer is the one this process sent, with every protection still on it. `header`
/// reads one header of the answer.
pub fn may_show(a: &Answer, header: impl Fn(&str) -> Option<String>) -> bool {
    a.url == policy::PAGE
        && a.main_frame
        && a.status == 200
        && a.can_show
        && !a.already
        && policy::required()
            .iter()
            .all(|(name, value)| header(name).as_ref() == Some(value))
}

/// Whether a request to the scheme is answered: the page's own address, once.
pub fn may_serve(url: &str, method: &str, already: bool) -> bool {
    url == policy::PAGE && method == "GET" && !already
}

/// Whether the context menu keeps an item. A list of what stays, not of what goes: an item a
/// newer macOS adds (or a service, or one with no identifier) is gone by default.
pub fn keeps_menu_item(identifier: Option<&str>) -> bool {
    matches!(
        identifier,
        Some("WKMenuItemIdentifierCopy" | "WKMenuItemIdentifierPaste")
    )
}

/// One protection, and whether it read back as set.
pub type Protection = (&'static str, bool);

/// The first protection that is not on, or that all are.
pub fn all_on(protections: &[Protection]) -> Result<(), &'static str> {
    match protections.iter().find(|(_, on)| !on) {
        Some((name, _)) => Err(name),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first() -> Navigation<'static> {
        Navigation {
            url: policy::PAGE,
            main_frame: true,
            already: false,
            ours: true,
            download: false,
            lockdown: true,
        }
    }

    #[test]
    fn only_from_macos_13() {
        assert!(!available(11));
        assert!(!available(12));
        assert!(available(13));
        assert!(available(27));
    }

    #[test]
    fn the_first_load_is_let_in() {
        assert!(may_navigate(&first()));
    }

    #[test]
    fn every_other_navigation_is_denied() {
        for (why, n) in [
            (
                "a reload",
                Navigation {
                    already: true,
                    ..first()
                },
            ),
            (
                "a frame, or a new window",
                Navigation {
                    main_frame: false,
                    ..first()
                },
            ),
            (
                "a link, a form, back or forward",
                Navigation {
                    ours: false,
                    ..first()
                },
            ),
            (
                "a download",
                Navigation {
                    download: true,
                    ..first()
                },
            ),
            (
                "without Lockdown Mode",
                Navigation {
                    lockdown: false,
                    ..first()
                },
            ),
        ] {
            assert!(!may_navigate(&n), "{why}");
        }
        for url in [
            "",
            "about:blank",
            "about:srcdoc",
            "kehikko-page://page",
            "kehikko-page://page/#top",
            "kehikko-page://page/?x",
            "kehikko-page://page/other",
            "kehikko-page://other/",
            "KEHIKKO-PAGE://page/",
            "kehikko-page:page",
            "https://example.com/",
            "http://127.0.0.1:4170/",
            "file:///etc/hosts",
            "data:text/html,x",
            "blob:null/1",
            "javascript:1",
            "mailto:a@b.c",
            "kehikot://open",
        ] {
            assert!(!may_navigate(&Navigation { url, ..first() }), "{url}");
        }
    }

    fn answer() -> Answer<'static> {
        Answer {
            url: policy::PAGE,
            main_frame: true,
            status: 200,
            can_show: true,
            already: false,
        }
    }

    fn sent(name: &str) -> Option<String> {
        policy::headers(9)
            .into_iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v)
    }

    #[test]
    fn the_answer_this_process_sent_is_shown() {
        assert!(may_show(&answer(), sent));
    }

    #[test]
    fn an_answer_that_is_not_ours_is_not_shown() {
        for a in [
            Answer {
                url: "https://example.com/",
                ..answer()
            },
            Answer {
                main_frame: false,
                ..answer()
            },
            Answer {
                status: 204,
                ..answer()
            },
            Answer {
                can_show: false,
                ..answer()
            },
            Answer {
                already: true,
                ..answer()
            },
        ] {
            assert!(!may_show(&a, sent), "{a:?}");
        }
    }

    #[test]
    fn an_answer_missing_or_changing_any_protection_is_not_shown() {
        for (gone, _) in policy::required() {
            assert!(
                !may_show(&answer(), |n| sent(n).filter(|_| n != gone)),
                "without {gone}"
            );
            assert!(
                !may_show(&answer(), |n| sent(n).map(|v| if n == gone {
                    format!("{v} x")
                } else {
                    v
                })),
                "another {gone}"
            );
        }
        assert!(!may_show(&answer(), |_| None));
    }

    #[test]
    fn the_page_is_served_once_and_only_the_page() {
        assert!(may_serve(policy::PAGE, "GET", false));
        assert!(!may_serve(policy::PAGE, "GET", true));
        assert!(!may_serve(policy::PAGE, "POST", false));
        assert!(!may_serve(policy::PAGE, "HEAD", false));
        assert!(!may_serve("kehikko-page://page/favicon.ico", "GET", false));
        assert!(!may_serve("kehikko-page://page/#x", "GET", false));
        assert!(!may_serve("", "GET", false));
    }

    #[test]
    fn the_context_menu_keeps_copy_and_paste_only() {
        assert!(keeps_menu_item(Some("WKMenuItemIdentifierCopy")));
        assert!(keeps_menu_item(Some("WKMenuItemIdentifierPaste")));
        for id in [
            "WKMenuItemIdentifierCopyLink",
            "WKMenuItemIdentifierCopyImage",
            "WKMenuItemIdentifierDownloadLinkedFile",
            "WKMenuItemIdentifierDownloadImage",
            "WKMenuItemIdentifierInspectElement",
            "WKMenuItemIdentifierLookUp",
            "WKMenuItemIdentifierOpenLink",
            "WKMenuItemIdentifierOpenLinkInNewWindow",
            "WKMenuItemIdentifierReload",
            "WKMenuItemIdentifierSearchWeb",
            "WKMenuItemIdentifierShareMenu",
            "WKMenuItemIdentifierTranslate",
            "WKMenuItemIdentifierSomethingNew",
            "",
        ] {
            assert!(!keeps_menu_item(Some(id)), "{id}");
        }
        assert!(!keeps_menu_item(None));
    }

    #[test]
    fn one_protection_off_is_named_and_stops_it() {
        assert_eq!(all_on(&[]), Ok(()));
        assert_eq!(all_on(&[("a", true), ("b", true)]), Ok(()));
        assert_eq!(all_on(&[("a", true), ("b", false), ("c", false)]), Err("b"));
    }
}
