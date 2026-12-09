//! The address the window opens the host's page at: with the host's launch code,
//! so the page is given its session.
//!
//! A host from protocol 2.148.0 on keeps a launch secret per port, readable only
//! by this account, in `launch/<port>` under the machine directory (`~/Library/Application Support/Kehikot/launch/<port>`, or
//! `$KEHIKOT_LAUNCH_DIR/<port>`). Every request to it must then carry that secret
//! — a program as its bearer token — or the session cookie the host sets on its
//! own page once the page was opened at `/?kehikot-launch=<code>`. The code is
//! derived from the secret (HMAC-SHA256 of `"kehikot launch"` keyed by it,
//! base64url), so the address bar never shows the secret itself. The host takes
//! the code, sets the cookie, and sends the window on to the page without it.
//!
//! This is read every time the window is sent to the host (`go` in `lib.rs`): on
//! the first start, after the supervisor brings a crashed host back, and on an
//! adopted host. The host keeps its secret across restarts and mints a new one
//! only when the file is gone or not safely its own (deleting it rotates the
//! secret), so the file is read afresh each time rather than remembered. No file (a host from before 2.148.0, or not written yet) means the
//! plain page, as before: that host asks nothing.

use base64::Engine as _;
use sha2::{Digest, Sha256};
use std::path::PathBuf;

/// The query parameter the host takes the code from (`LAUNCH_PARAM` in the protocol).
pub const LAUNCH_PARAM: &str = "kehikot-launch";

/// Where the host on `port` keeps its secret.
pub fn secret_file(port: u16) -> PathBuf {
    let dir = std::env::var("KEHIKOT_LAUNCH_DIR")
        .ok()
        .filter(|d| !d.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let home = std::env::var("HOME").map(PathBuf::from).unwrap_or_default();
            home.join("Library").join("Application Support").join("Kehikot").join("launch")
        });
    dir.join(port.to_string())
}

/// A secret as the host writes it: 43 to 128 base64url characters. Anything
/// else is not one, and is never used as a key. Pure.
pub fn valid_secret(text: &str) -> Option<&str> {
    let s = text.trim();
    let ok = (43..=128).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    ok.then_some(s)
}

/// HMAC-SHA256 (RFC 2104). Pure.
fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    const BLOCK: usize = 64;
    let mut block = [0u8; BLOCK];
    if key.len() > BLOCK {
        block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let mut inner = Sha256::new();
    inner.update(block.map(|b| b ^ 0x36));
    inner.update(message);
    let mut outer = Sha256::new();
    outer.update(block.map(|b| b ^ 0x5c));
    outer.update(inner.finalize());
    outer.finalize().into()
}

/// The launch code for `secret`: what the host's `launchCode` derives. Pure.
pub fn launch_code(secret: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(hmac_sha256(secret.as_bytes(), b"kehikot launch"))
}

/// The address to open for a host whose API is on `api_port` and whose page is
/// `page`: the host's own `/?kehikot-launch=<code>` when `secret` is one (the
/// host sends the window on to its page, Vite's in a checkout), else `page`. Pure.
pub fn address_with(secret: Option<&str>, api_port: u16, page: &str) -> String {
    match secret.and_then(valid_secret) {
        Some(secret) => format!("http://127.0.0.1:{api_port}/?{LAUNCH_PARAM}={}", launch_code(secret)),
        None => page.to_string(),
    }
}

/// The address to open now: the secret file read afresh.
pub fn address(api_port: u16, page: &str) -> String {
    let kept = std::fs::read_to_string(secret_file(api_port)).ok();
    address_with(kept.as_deref(), api_port, page)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 4231, test case 2: the HMAC itself is the standard one.
    #[test]
    fn hmac_matches_rfc_4231() {
        let mac = hmac_sha256(b"Jefe", b"what do ya want for nothing?");
        let hex: String = mac.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
    }

    /// RFC 4231, test case 6: a key longer than the block is hashed first.
    #[test]
    fn hmac_hashes_a_long_key() {
        let mac = hmac_sha256(&[0xaa; 131], b"Test Using Larger Than Block-Size Key - Hash Key First");
        let hex: String = mac.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54");
    }

    /// The same code the protocol's `launchCode` gives for this secret
    /// (`createHmac('sha256', secret).update('kehikot launch').digest('base64url')`).
    #[test]
    fn the_code_is_the_protocols() {
        let secret = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        assert_eq!(launch_code(secret), PROTOCOL_CODE);
    }
    /// Computed with kehikot-module-protocol 2.148.0's `launchCode`.
    const PROTOCOL_CODE: &str = "_6qMv9uJnXiACAdJDm8iWgSgbwIZyW7eLm8FxXlD0UU";

    #[test]
    fn opens_the_hosts_landing_with_the_code_never_the_secret() {
        let secret = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQ";
        let at = address_with(Some(&format!("{secret}\n")), 4180, "http://127.0.0.1:4181/");
        assert_eq!(at, format!("http://127.0.0.1:4180/?kehikot-launch={}", launch_code(secret)));
        assert!(!at.contains(secret));
    }

    #[test]
    fn no_secret_or_not_one_opens_the_plain_page() {
        assert_eq!(address_with(None, 4170, "http://127.0.0.1:4170/"), "http://127.0.0.1:4170/");
        assert_eq!(address_with(Some("short"), 4170, "http://127.0.0.1:4170/"), "http://127.0.0.1:4170/");
        assert_eq!(address_with(Some(&"a".repeat(42)), 4170, "p"), "p");
        assert_eq!(address_with(Some(&format!("{}!", "a".repeat(43))), 4170, "p"), "p");
    }

    #[test]
    fn one_file_per_port() {
        assert!(secret_file(4170).ends_with("launch/4170"));
    }
}
