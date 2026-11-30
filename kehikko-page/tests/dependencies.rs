//! It holds no network client, and cannot come to hold one unnoticed: every crate it is built
//! from, on every platform, is on this list.

use std::path::Path;
use std::process::Command;

const CRATES: [&str; 10] = [
    "bitflags",
    "block2",
    "kehikko-page",
    "libc",
    "objc2",
    "objc2-app-kit",
    "objc2-core-foundation",
    "objc2-encode",
    "objc2-foundation",
    "objc2-web-kit",
];

#[test]
fn cargo_tree_is_exactly_the_list() {
    let out = Command::new(env!("CARGO"))
        .args(["tree", "--locked", "--target", "all", "--edges", "all"])
        .args(["--prefix", "none", "--format", "{p}"])
        .arg("--manifest-path")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    let mut names: Vec<_> = text
        .lines()
        .filter_map(|l| l.split_whitespace().next())
        .collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names, CRATES);
}

#[test]
fn the_lock_file_holds_nothing_else() {
    let lock = include_str!("../Cargo.lock");
    let mut names: Vec<_> = lock
        .lines()
        .filter_map(|l| l.strip_prefix("name = \"")?.strip_suffix('"'))
        .collect();
    names.sort_unstable();
    // Locked because a feature nobody here turns on could ask for it; `cargo tree` above shows
    // that it is not built. It is Grand Central Dispatch, not a network client either.
    names.retain(|n| *n != "dispatch2");
    assert_eq!(names, CRATES);
}

#[test]
fn the_source_reaches_for_no_network_and_starts_nothing() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for file in std::fs::read_dir(src).unwrap() {
        let path = file.unwrap().path();
        let text = std::fs::read_to_string(&path).unwrap();
        for word in [
            "std::net",
            "TcpStream",
            "TcpListener",
            "UdpSocket",
            "UnixStream",
            "NSURLSession",
            "NSURLConnection",
            "dataTaskWith",
            "contentsOfURL",
            "libc::socket",
            "libc::connect",
            "process::Command",
            "Command::new",
            "addScriptMessageHandler",
            "addUserScript",
            "evaluateJavaScript",
            "callAsyncJavaScript",
            "developerExtrasEnabled",
            "setInspectable(true)",
            "NSWorkspace",
            "openURL",
        ] {
            assert!(!text.contains(word), "{} says {word}", path.display());
        }
    }
}
