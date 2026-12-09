//! The network a work machine has, handed to the host this app starts.
//!
//! ## The failure this exists for
//!
//! An app launched from Finder inherits no shell, so none of the `HTTPS_PROXY`
//! a person's `.zshrc` sets, and Bun reads no proxy from System Settings on its
//! own. On a work network that only reaches the internet through a proxy, the
//! host could then reach nothing outside the machine: no module list, no
//! install, no update check — while Safari, on the same Mac, works. And a
//! network that inspects TLS (a company root certificate in the keychain)
//! fails every request Bun makes, because Bun trusts only its own copy of the
//! Mozilla roots unless told otherwise.
//!
//! So, before the host starts, this reads the system's proxy settings and the
//! person's own variables, and builds the environment the host gets:
//!
//! - `HTTPS_PROXY`/`HTTP_PROXY` (and the lower-case spellings, which `curl` and
//!   `git` read) from System Settings when a manual proxy is on — unless the
//!   person set either spelling themselves, which always wins.
//! - `NO_PROXY` always, with `127.0.0.1`, `localhost` and `::1` first. The host
//!   talks to every module over loopback; a proxy in that path is a module that
//!   never answers. The person's own entries and the system's exceptions are
//!   kept after them.
//! - `NODE_USE_SYSTEM_CA=1`: Bun (1.2.23 and later; the app bundles 1.4.4)
//!   then trusts the system's root certificates beside its own, as Node does
//!   with `--use-system-ca`. Measured with the bundled version: a compiled
//!   binary's default store went from 118 to 143 certificates on this Mac with
//!   it set. An environment variable rather than the flag, because a compiled
//!   host passes its arguments to the program, not to Bun. A value the person
//!   set is kept.
//!
//! Only manual proxies are read. A proxy auto-config script (PAC) is a program
//! to run per URL; Bun has no place to run one, and nothing here pretends to.
//!
//! The reading is one call to `configd` (`SCDynamicStoreCopyProxies`, the same
//! dictionary `scutil --proxy` prints and `CFNetworkCopySystemProxySettings`
//! returns for manual proxies), made on the thread that starts the host, never
//! on the main thread. Everything that decides is pure and tested below.

use std::collections::BTreeMap;

/// Always kept out of any proxy: the host reaches its modules here.
pub const LOOPBACK: [&str; 3] = ["127.0.0.1", "localhost", "::1"];

/// One value from the system's proxy dictionary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fact {
    Number(i64),
    Text(String),
    List(Vec<String>),
}

/// The system's proxy dictionary, as plain values.
pub type Settings = BTreeMap<String, Fact>;

/// The manual proxies the system says are on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SystemProxy {
    pub http: Option<String>,
    pub https: Option<String>,
    /// Hosts the system bypasses the proxy for, in `NO_PROXY` spelling.
    pub exceptions: Vec<String>,
}

/// Read the proxies out of the system's dictionary. Pure.
pub fn parse(settings: &Settings) -> SystemProxy {
    SystemProxy {
        http: proxy_url(settings, "HTTP"),
        https: proxy_url(settings, "HTTPS"),
        exceptions: match settings.get("ExceptionsList") {
            Some(Fact::List(items)) => items.iter().filter_map(|e| exception(e)).collect(),
            _ => Vec::new(),
        },
    }
}

/// `http://host:port` for one scheme (`HTTP` or `HTTPS`), when it is enabled
/// and names a host. The URL scheme is `http` for both: the connection to the
/// proxy itself is plain, and HTTPS goes through it as a `CONNECT` tunnel.
fn proxy_url(settings: &Settings, scheme: &str) -> Option<String> {
    let enabled =
        matches!(settings.get(&format!("{scheme}Enable")), Some(Fact::Number(n)) if *n != 0);
    if !enabled {
        return None;
    }
    let host = match settings.get(&format!("{scheme}Proxy")) {
        Some(Fact::Text(h)) => h.trim(),
        _ => return None,
    };
    if host.is_empty()
        || host
            .chars()
            .any(|c| c.is_whitespace() || c == '/' || c == '@')
    {
        return None;
    }
    // An IPv6 literal needs brackets in a URL.
    let host = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_string()
    };
    match settings.get(&format!("{scheme}Port")) {
        Some(Fact::Number(port)) if (1..=65535).contains(port) => {
            Some(format!("http://{host}:{port}"))
        }
        _ => Some(format!("http://{host}")),
    }
}

/// One of the system's exceptions in `NO_PROXY` spelling: `*.corp.example`
/// becomes `.corp.example`. A CIDR range (`169.254/16`) is left out: macOS
/// abbreviates them in a way no `NO_PROXY` reader understands.
fn exception(entry: &str) -> Option<String> {
    let entry = entry.trim();
    if entry.is_empty() || entry.contains('/') || entry.contains(char::is_whitespace) {
        return None;
    }
    Some(match entry.strip_prefix("*.") {
        Some(rest) => format!(".{rest}"),
        None => entry.to_string(),
    })
}

/// The variables to set on the host, given the system's proxies and the
/// variables this app inherited (`inherited(name)`). Pure.
///
/// What the person set is never overridden: a proxy either spelling names is
/// kept as it is, and their `NO_PROXY` entries are kept, after loopback.
pub fn environment(
    system: &SystemProxy,
    inherited: impl Fn(&str) -> Option<String>,
) -> Vec<(String, String)> {
    let given = |upper: &str, lower: &str| {
        inherited(upper)
            .or_else(|| inherited(lower))
            .filter(|v| !v.trim().is_empty())
    };
    let mut out = Vec::new();

    for (upper, lower, from_system) in [
        ("HTTPS_PROXY", "https_proxy", &system.https),
        ("HTTP_PROXY", "http_proxy", &system.http),
    ] {
        if given(upper, lower).is_some() {
            continue;
        }
        if let Some(url) = from_system {
            out.push((upper.to_string(), url.clone()));
            out.push((lower.to_string(), url.clone()));
        }
    }

    let mut bypass: Vec<String> = LOOPBACK.iter().map(|h| h.to_string()).collect();
    let mine = given("NO_PROXY", "no_proxy").unwrap_or_default();
    for entry in mine
        .split(',')
        .map(str::trim)
        .map(str::to_string)
        .chain(system.exceptions.iter().cloned())
    {
        if !entry.is_empty() && !bypass.contains(&entry) {
            bypass.push(entry);
        }
    }
    let bypass = bypass.join(",");
    out.push(("NO_PROXY".to_string(), bypass.clone()));
    out.push(("no_proxy".to_string(), bypass));

    if inherited("NODE_USE_SYSTEM_CA").is_none() {
        out.push(("NODE_USE_SYSTEM_CA".to_string(), "1".to_string()));
    }
    out
}

/// The environment for a host about to start: the system's proxies now, and
/// this process's own variables.
pub fn for_host() -> Vec<(String, String)> {
    environment(&parse(&system_settings()), |name| std::env::var(name).ok())
}

/// The system's proxy dictionary. Empty when it cannot be read, which is the
/// same as "no proxy": the host then starts as it always did.
#[cfg(target_os = "macos")]
fn system_settings() -> Settings {
    use core_foundation::array::CFArray;
    use core_foundation::base::{CFType, TCFType};
    use core_foundation::number::CFNumber;
    use core_foundation::string::CFString;
    use system_configuration::dynamic_store::SCDynamicStoreBuilder;

    let mut out = Settings::new();
    let Some(store) = SCDynamicStoreBuilder::new("kehikot").build() else {
        return out;
    };
    let Some(dict) = store.get_proxies() else {
        return out;
    };
    let (keys, values) = dict.get_keys_and_values();
    for (key, value) in keys.into_iter().zip(values) {
        // Both come from a dictionary that lives until the end of this
        // function; `wrap_under_get_rule` retains each for as long as it is used.
        let key = unsafe { CFType::wrap_under_get_rule(key as _) };
        let value = unsafe { CFType::wrap_under_get_rule(value as _) };
        let Some(key) = key.downcast::<CFString>() else {
            continue;
        };
        let fact = if let Some(n) = value.downcast::<CFNumber>() {
            n.to_i64().map(Fact::Number)
        } else if let Some(s) = value.downcast::<CFString>() {
            Some(Fact::Text(s.to_string()))
        } else {
            value.downcast::<CFArray>().map(|list| {
                Fact::List(
                    list.iter()
                        .filter_map(|item| {
                            unsafe { CFType::wrap_under_get_rule(*item as _) }
                                .downcast::<CFString>()
                        })
                        .map(|s| s.to_string())
                        .collect(),
                )
            })
        };
        if let Some(fact) = fact {
            out.insert(key.to_string(), fact);
        }
    }
    out
}

#[cfg(not(target_os = "macos"))]
fn system_settings() -> Settings {
    Settings::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(pairs: &[(&str, Fact)]) -> Settings {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect()
    }

    fn get<'a>(env: &'a [(String, String)], name: &str) -> Option<&'a str> {
        env.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    fn nothing(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn reads_a_manual_proxy() {
        let s = settings(&[
            ("HTTPEnable", Fact::Number(1)),
            ("HTTPProxy", Fact::Text("proxy.corp.example".into())),
            ("HTTPPort", Fact::Number(8080)),
            ("HTTPSEnable", Fact::Number(1)),
            ("HTTPSProxy", Fact::Text("secure.corp.example".into())),
            ("HTTPSPort", Fact::Number(3128)),
            (
                "ExceptionsList",
                Fact::List(vec![
                    "*.local".into(),
                    "169.254/16".into(),
                    "intranet".into(),
                ]),
            ),
        ]);
        assert_eq!(
            parse(&s),
            SystemProxy {
                http: Some("http://proxy.corp.example:8080".into()),
                https: Some("http://secure.corp.example:3128".into()),
                exceptions: vec![".local".into(), "intranet".into()],
            }
        );
    }

    #[test]
    fn a_disabled_or_empty_proxy_is_none() {
        let s = settings(&[
            ("HTTPEnable", Fact::Number(0)),
            ("HTTPProxy", Fact::Text("proxy".into())),
            ("HTTPSEnable", Fact::Number(1)),
            ("HTTPSProxy", Fact::Text("  ".into())),
        ]);
        assert_eq!(parse(&s), SystemProxy::default());
        assert_eq!(parse(&Settings::new()), SystemProxy::default());
    }

    #[test]
    fn a_proxy_without_a_port_or_with_ipv6() {
        let s = settings(&[
            ("HTTPSEnable", Fact::Number(1)),
            ("HTTPSProxy", Fact::Text("fd00::1".into())),
            ("HTTPSPort", Fact::Number(0)),
        ]);
        assert_eq!(parse(&s).https.as_deref(), Some("http://[fd00::1]"));
    }

    #[test]
    fn refuses_a_host_that_would_change_the_url() {
        let s = settings(&[
            ("HTTPSEnable", Fact::Number(1)),
            ("HTTPSProxy", Fact::Text("user@evil/x".into())),
        ]);
        assert_eq!(parse(&s).https, None);
    }

    #[test]
    fn exports_the_system_proxy_in_both_spellings() {
        let system = SystemProxy {
            http: Some("http://p:1".into()),
            https: Some("http://p:2".into()),
            exceptions: vec![],
        };
        let env = environment(&system, nothing);
        assert_eq!(get(&env, "HTTPS_PROXY"), Some("http://p:2"));
        assert_eq!(get(&env, "https_proxy"), Some("http://p:2"));
        assert_eq!(get(&env, "HTTP_PROXY"), Some("http://p:1"));
        assert_eq!(get(&env, "http_proxy"), Some("http://p:1"));
    }

    #[test]
    fn keeps_the_persons_own_proxy() {
        let system = SystemProxy {
            http: Some("http://sys:1".into()),
            https: Some("http://sys:2".into()),
            exceptions: vec![],
        };
        let env = environment(&system, |n| {
            (n == "https_proxy").then(|| "http://mine:9".to_string())
        });
        // Not set at all: the inherited value passes through untouched.
        assert_eq!(get(&env, "HTTPS_PROXY"), None);
        assert_eq!(get(&env, "https_proxy"), None);
        assert_eq!(get(&env, "HTTP_PROXY"), Some("http://sys:1"));
    }

    #[test]
    fn no_proxy_means_no_proxy_variables() {
        let env = environment(&SystemProxy::default(), nothing);
        assert_eq!(get(&env, "HTTPS_PROXY"), None);
        assert_eq!(get(&env, "HTTP_PROXY"), None);
    }

    #[test]
    fn loopback_is_always_excluded_first() {
        let cases: Vec<(SystemProxy, Option<&str>)> = vec![
            (SystemProxy::default(), None),
            (
                SystemProxy {
                    https: Some("http://p:1".into()),
                    ..Default::default()
                },
                Some("corp.example,localhost"),
            ),
            (
                SystemProxy {
                    exceptions: vec![".local".into(), "::1".into()],
                    ..Default::default()
                },
                Some(""),
            ),
        ];
        for (system, mine) in cases {
            let env = environment(&system, |n| {
                (n == "NO_PROXY")
                    .then(|| mine.map(str::to_string))
                    .flatten()
            });
            for name in ["NO_PROXY", "no_proxy"] {
                let value = get(&env, name).expect("NO_PROXY is always set");
                assert!(
                    value.starts_with("127.0.0.1,localhost,::1"),
                    "{name}={value}"
                );
                let entries: Vec<&str> = value.split(',').collect();
                for host in LOOPBACK {
                    assert_eq!(
                        entries.iter().filter(|e| **e == host).count(),
                        1,
                        "{host} once in {value}"
                    );
                }
            }
        }
    }

    #[test]
    fn keeps_the_persons_and_the_systems_exceptions() {
        let system = SystemProxy {
            exceptions: vec![".local".into()],
            ..Default::default()
        };
        let env = environment(&system, |n| {
            (n == "no_proxy").then(|| " corp.example ,, ".to_string())
        });
        assert_eq!(
            get(&env, "NO_PROXY"),
            Some("127.0.0.1,localhost,::1,corp.example,.local")
        );
    }

    #[test]
    fn trusts_the_system_certificates_unless_told_otherwise() {
        assert_eq!(
            get(
                &environment(&SystemProxy::default(), nothing),
                "NODE_USE_SYSTEM_CA"
            ),
            Some("1")
        );
        let env = environment(&SystemProxy::default(), |n| {
            (n == "NODE_USE_SYSTEM_CA").then(|| "0".to_string())
        });
        assert_eq!(get(&env, "NODE_USE_SYSTEM_CA"), None);
    }
}
