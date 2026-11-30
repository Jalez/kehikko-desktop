//! What the page is served with: its one address, the response headers, and the rule list that
//! stops every request but that one.

/// The scheme only this process answers, and the page's one address under it.
pub const SCHEME: &str = "kehikko-page";
pub const PAGE: &str = "kehikko-page://page/";

/// The page's content security policy.
///
/// `sandbox allow-scripts` gives it an opaque origin (no storage, no cookies, no same origin as
/// anything) and no forms, popups, dialogs, downloads or top navigation. The rest is
/// `default-src 'none'` with what a page written in one file needs: its own inline script and
/// style, and `data:` pictures, sounds and fonts. Nothing here can name an address. `blob:` is
/// left out because the rule list below would stop it anyway.
pub const CSP: &str = "sandbox allow-scripts; default-src 'none'; \
script-src 'unsafe-inline' 'unsafe-eval'; style-src 'unsafe-inline'; \
img-src data:; media-src data:; font-src data:; \
connect-src 'none'; worker-src 'none'; frame-src 'none'; object-src 'none'; manifest-src 'none'; \
form-action 'none'; base-uri 'none'; frame-ancestors 'none'";

pub const CONTENT_TYPE: &str = "text/html; charset=utf-8";

/// Features a page could otherwise ask a person for. All off, for every origin.
pub const FEATURES_OFF: [&str; 20] = [
    "accelerometer",
    "autoplay",
    "bluetooth",
    "camera",
    "clipboard-read",
    "display-capture",
    "encrypted-media",
    "fullscreen",
    "gamepad",
    "geolocation",
    "gyroscope",
    "hid",
    "magnetometer",
    "microphone",
    "midi",
    "payment",
    "publickey-credentials-get",
    "screen-wake-lock",
    "usb",
    "web-share",
];

pub fn permissions_policy() -> String {
    FEATURES_OFF
        .iter()
        .map(|f| format!("{f}=()"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Every header of the one answer.
pub fn headers(length: usize) -> Vec<(&'static str, String)> {
    vec![
        ("Content-Type", CONTENT_TYPE.into()),
        ("Content-Length", length.to_string()),
        ("Content-Security-Policy", CSP.into()),
        ("Permissions-Policy", permissions_policy()),
        ("X-Content-Type-Options", "nosniff".into()),
        ("Cache-Control", "no-store".into()),
        ("Referrer-Policy", "no-referrer".into()),
        ("Cross-Origin-Resource-Policy", "same-origin".into()),
        ("X-DNS-Prefetch-Control", "off".into()),
        ("X-Frame-Options", "DENY".into()),
    ]
}

/// The headers the window checks on the answer WebKit received, before it lets the page in.
pub fn required() -> Vec<(&'static str, String)> {
    headers(0)
        .into_iter()
        .filter(|(name, _)| *name != "Content-Length")
        .collect()
}

/// The name the rule list is compiled under.
pub const RULES_NAME: &str = "kehikko-page-nothing-else-1";

/// WebKit's content rule list: block every address, then let exactly the page's own through. It
/// is asked for every kind of request, including the ones a content security policy does not
/// hold (`preconnect`, DNS prefetch), and it is compiled before anything is loaded.
pub const RULES: &str = r#"[
  { "trigger": { "url-filter": ".*" }, "action": { "type": "block" } },
  { "trigger": { "url-filter": "^kehikko-page://page/$" }, "action": { "type": "ignore-previous-rules" } }
]"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn directives() -> Vec<(&'static str, Vec<&'static str>)> {
        CSP.split(';')
            .map(|d| {
                let mut words = d.split_whitespace();
                (words.next().unwrap(), words.collect())
            })
            .collect()
    }

    fn directive(name: &str) -> Vec<&'static str> {
        let found: Vec<_> = directives()
            .into_iter()
            .filter(|(n, _)| *n == name)
            .collect();
        assert_eq!(found.len(), 1, "{name} once");
        found[0].1.clone()
    }

    #[test]
    fn the_sandbox_allows_scripts_and_nothing_else() {
        assert!(CSP.starts_with("sandbox allow-scripts; default-src 'none';"));
        assert_eq!(directive("sandbox"), ["allow-scripts"]);
    }

    #[test]
    fn nothing_in_the_policy_names_an_address() {
        for (name, values) in directives() {
            for v in values {
                assert!(
                    [
                        "allow-scripts",
                        "'none'",
                        "'unsafe-inline'",
                        "'unsafe-eval'",
                        "data:"
                    ]
                    .contains(&v),
                    "{name} {v}"
                );
            }
        }
        for closed in [
            "default-src",
            "connect-src",
            "worker-src",
            "frame-src",
            "object-src",
            "manifest-src",
            "form-action",
            "base-uri",
            "frame-ancestors",
        ] {
            assert_eq!(directive(closed), ["'none'"], "{closed}");
        }
        for code in ["script-src", "style-src"] {
            assert!(!directive(code).contains(&"data:"), "{code}");
        }
    }

    #[test]
    fn the_headers_are_one_line_each_and_plain() {
        for (name, value) in headers(7) {
            assert!(
                name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
                "{name}"
            );
            assert!(
                value.bytes().all(|b| (0x20..0x7f).contains(&b)),
                "{name}: {value}"
            );
            assert!(!value.contains("  "), "{name}: {value}");
        }
    }

    #[test]
    fn the_headers_say_no_store_nosniff_and_html() {
        let all = headers(7);
        let get = |n: &str| all.iter().find(|(name, _)| *name == n).unwrap().1.clone();
        assert_eq!(get("Cache-Control"), "no-store");
        assert_eq!(get("X-Content-Type-Options"), "nosniff");
        assert_eq!(get("Content-Type"), "text/html; charset=utf-8");
        assert_eq!(get("Content-Length"), "7");
        assert_eq!(get("Content-Security-Policy"), CSP);
        assert_eq!(get("Referrer-Policy"), "no-referrer");
        assert!(!all
            .iter()
            .any(|(n, _)| n.eq_ignore_ascii_case("access-control-allow-origin")));
        assert!(!all
            .iter()
            .any(|(n, _)| n.eq_ignore_ascii_case("link") || n.eq_ignore_ascii_case("refresh")));
    }

    #[test]
    fn what_is_checked_is_what_is_sent() {
        let sent = headers(0);
        let checked = required();
        assert_eq!(checked.len(), sent.len() - 1);
        assert!(checked.iter().all(|c| sent.contains(c)));
        assert!(checked.iter().any(|(n, _)| *n == "Content-Security-Policy"));
    }

    #[test]
    fn every_feature_is_off() {
        let policy = permissions_policy();
        for feature in [
            "camera",
            "microphone",
            "geolocation",
            "display-capture",
            "fullscreen",
        ] {
            assert!(
                policy.split(", ").any(|p| p == format!("{feature}=()")),
                "{feature}"
            );
        }
        assert!(!policy.contains('*') && !policy.contains("self"));
    }

    #[test]
    fn the_rule_list_blocks_everything_and_then_lets_one_address_through() {
        // Parsed by hand: a JSON crate would be a dependency for one constant.
        let squeezed: String = RULES.chars().filter(|c| !c.is_whitespace()).collect();
        let block = r#"{"trigger":{"url-filter":".*"},"action":{"type":"block"}}"#;
        let except = format!(
            r#"{{"trigger":{{"url-filter":"^{PAGE}$"}},"action":{{"type":"ignore-previous-rules"}}}}"#
        );
        // The order is the meaning: an exception before the block would except nothing.
        assert_eq!(squeezed, format!("[{block},{except}]"));
    }

    #[test]
    fn the_exception_matches_the_page_and_no_other_address() {
        // The filter is anchored at both ends and has no regular-expression characters in it.
        assert!(PAGE
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b"-:/".contains(&b)));
        assert!(PAGE.starts_with(&format!("{SCHEME}://")) && PAGE.ends_with('/'));
        assert!(RULES.contains(&format!("\"^{PAGE}$\"")));
    }
}
