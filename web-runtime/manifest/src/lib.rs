//! A Kehikot web runtime: the folder that holds Chromium (CEF's framework) and its helper apps, apart from the app.
//!
//! ```text
//! Kehikot Web Runtime/
//!   runtime.json                                  this file's `Manifest`: versions, architecture, every file's hash
//!   Chromium Embedded Framework.framework/
//!   Kehikot Web Helper.app/                       and (GPU), (Renderer), (Plugin), (Alerts): one binary, five apps
//! ```
//!
//! Where the folder comes from (inside the app, or fetched on first use) is not decided here. Whoever finds one asks
//! `check`, which answers `Ready` only for a runtime of exactly the CEF this build was made for, for this machine's
//! architecture, whose files are every one of them the ones it was sealed with, and nothing more. A runtime that is
//! not is `Refused`, with a sentence that names what is wrong, and is never loaded.
//!
//! Hashing reads the whole folder (a few hundred megabytes): ask once, off the main thread, before the first view.

use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Component, Path};

/// The CEF this build of the app speaks: the `cef` crate's version, pinned with `=` in `web-runtime/engine/Cargo.toml`.
/// The monthly update (`cef-update.yml`) moves both; `the_pin_is_the_engines` holds them together.
pub const CEF: &str = "158.1.1";

/// runtime.json's own format. A runtime sealed in another format is refused, never guessed at.
pub const FORMAT: u64 = 1;

/// The file the manifest is in, at the top of the folder. It is the one file not listed in itself.
pub const MANIFEST: &str = "runtime.json";

/// The framework, and the helper apps, by the names Chromium derives the others from.
pub const FRAMEWORK: &str = "Chromium Embedded Framework.framework";
pub const HELPER: &str = "Kehikot Web Helper";
pub const HELPER_KINDS: [&str; 5] = ["", " (GPU)", " (Renderer)", " (Plugin)", " (Alerts)"];

/// This machine's architecture, spelled as runtime.json spells it.
pub fn this_arch() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "aarch64"
    } else if cfg!(target_arch = "x86_64") {
        "x86_64"
    } else {
        "other"
    }
}

/// What one entry of the folder is: a file and the SHA-256 of its bytes, or a symbolic link and where it points.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    File(String),
    Link(String),
}

impl Entry {
    fn said(&self) -> String {
        match self {
            Entry::File(hash) => hash.clone(),
            Entry::Link(to) => format!("link:{to}"),
        }
    }

    fn read(said: &str) -> Option<Entry> {
        if let Some(to) = said.strip_prefix("link:") {
            return Some(Entry::Link(to.to_owned()));
        }
        (said.len() == 64 && said.bytes().all(|b| b.is_ascii_hexdigit())).then(|| Entry::File(said.to_ascii_lowercase()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub cef: String,
    pub arch: String,
    /// Every entry of the folder but runtime.json, by its path from the top with `/` between names.
    pub files: BTreeMap<String, Entry>,
}

impl Manifest {
    pub fn to_json(&self) -> String {
        let files: serde_json::Map<String, serde_json::Value> =
            self.files.iter().map(|(path, entry)| (path.clone(), entry.said().into())).collect();
        let value = serde_json::json!({ "format": FORMAT, "cef": self.cef, "arch": self.arch, "files": files });
        serde_json::to_string_pretty(&value).expect("a manifest is always JSON") + "\n"
    }

    pub fn from_json(text: &str) -> Result<Manifest, String> {
        let value: serde_json::Value = serde_json::from_str(text).map_err(|_| "runtime.json is not JSON.".to_owned())?;
        let format = value.get("format").and_then(|f| f.as_u64());
        if format != Some(FORMAT) {
            return Err(format!("runtime.json is in format {}, and this app reads format {FORMAT}.", format.map_or("(none)".into(), |f| f.to_string())));
        }
        let text_of = |key: &str| value.get(key).and_then(|v| v.as_str()).map(str::to_owned).ok_or(format!("runtime.json has no {key}."));
        let cef = text_of("cef")?;
        let arch = text_of("arch")?;
        let listed = value.get("files").and_then(|f| f.as_object()).ok_or("runtime.json lists no files.".to_owned())?;
        let mut files = BTreeMap::new();
        for (path, said) in listed {
            if !safe(path) {
                return Err(format!("runtime.json names {path}, which is not a path inside the runtime."));
            }
            let entry = said.as_str().and_then(Entry::read).ok_or(format!("runtime.json says nothing readable of {path}."))?;
            files.insert(path.clone(), entry);
        }
        Ok(Manifest { cef, arch, files })
    }
}

/// A path inside the folder: relative, plain names, no `..`.
fn safe(path: &str) -> bool {
    !path.is_empty()
        && path != MANIFEST
        && Path::new(path).components().all(|c| matches!(c, Component::Normal(_)))
}

/// What a folder holds, read from the disk as `seal` and `check` both read it.
pub fn read_folder(dir: &Path) -> std::io::Result<BTreeMap<String, Entry>> {
    let mut files = BTreeMap::new();
    walk(dir, dir, &mut files)?;
    files.remove(MANIFEST);
    Ok(files)
}

/// The folder's names, without reading a byte of any file: what `Bytes::CoveredBySignature` compares.
fn list_folder(dir: &Path) -> std::io::Result<BTreeMap<String, Entry>> {
    let mut files = BTreeMap::new();
    walk_with(dir, dir, &mut files, false)?;
    files.remove(MANIFEST);
    Ok(files)
}

fn walk(top: &Path, dir: &Path, into: &mut BTreeMap<String, Entry>) -> std::io::Result<()> {
    walk_with(top, dir, into, true)
}

fn walk_with(top: &Path, dir: &Path, into: &mut BTreeMap<String, Entry>, hashed: bool) -> std::io::Result<()> {
    let mut names: Vec<_> = fs::read_dir(dir)?.collect::<Result<_, _>>()?;
    names.sort_by_key(|e| e.file_name());
    for entry in names {
        let path = entry.path();
        let kind = entry.file_type()?;
        let rel = path.strip_prefix(top).expect("under the top").components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");
        if kind.is_symlink() {
            into.insert(rel, Entry::Link(fs::read_link(&path)?.to_string_lossy().into_owned()));
        } else if kind.is_dir() {
            walk_with(top, &path, into, hashed)?;
        } else {
            into.insert(rel, Entry::File(if hashed { hash(&path)? } else { String::new() }));
        }
    }
    Ok(())
}

fn hash(path: &Path) -> std::io::Result<String> {
    let mut file = fs::File::open(path)?;
    let mut sha = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        sha.update(&buf[..n]);
    }
    Ok(sha.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Write runtime.json for the folder as it is now: the last step of making a runtime, after signing and stapling.
pub fn seal(dir: &Path, cef: &str, arch: &str) -> std::io::Result<Manifest> {
    let manifest = Manifest { cef: cef.to_owned(), arch: arch.to_owned(), files: read_folder(dir)? };
    fs::write(dir.join(MANIFEST), manifest.to_json())?;
    Ok(manifest)
}

/// What a folder is to this app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// No folder there: the app goes on without native views.
    Absent,
    /// Exactly the runtime this app was built for.
    Ready { cef: String },
    /// A folder that is not, and why, in a sentence a person reads. It is never loaded.
    Refused { why: String },
}

impl Status {
    pub fn to_json(&self) -> serde_json::Value {
        match self {
            Status::Absent => serde_json::json!({ "status": "absent" }),
            Status::Ready { cef } => serde_json::json!({ "status": "ready", "cef": cef }),
            Status::Refused { why } => serde_json::json!({ "status": "refused", "why": why }),
        }
    }
}

/// Where the manifest goes inside an app, from its `Contents`: codesign refuses a file that is not code in
/// `Contents/Frameworks`, where the framework and the helpers are.
pub const IN_APP_MANIFEST: &str = "Resources/web-runtime.json";

/// Whether every file's bytes are hashed. Inside a signed app the code signature already covers every byte (and the
/// system checks it as each page of code is loaded), so there the check reads the manifest and the names only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bytes {
    Hashed,
    CoveredBySignature,
}

/// The one check: is the folder at `dir` the runtime for CEF `cef` on `arch`, whole and unchanged?
pub fn check(dir: &Path, cef: &str, arch: &str) -> Status {
    check_at(dir, &dir.join(MANIFEST), cef, arch, Bytes::Hashed)
}

/// The runtime as an app holds it (`Contents/Frameworks`, the manifest at `IN_APP_MANIFEST`): absent when the app
/// was built without it.
pub fn check_in_app(contents: &Path, cef: &str, arch: &str) -> Status {
    let manifest = contents.join(IN_APP_MANIFEST);
    if !manifest.is_file() {
        return Status::Absent;
    }
    check_at(&contents.join("Frameworks"), &manifest, cef, arch, Bytes::CoveredBySignature)
}

/// The check of the files under `dir` against the manifest at `manifest`.
pub fn check_at(dir: &Path, manifest: &Path, cef: &str, arch: &str, bytes: Bytes) -> Status {
    if !dir.is_dir() {
        return Status::Absent;
    }
    let refused = |why: String| Status::Refused { why };
    let text = match fs::read_to_string(manifest) {
        Ok(text) => text,
        Err(_) => return refused("The runtime has no runtime.json.".into()),
    };
    let manifest = match Manifest::from_json(&text) {
        Ok(m) => m,
        Err(why) => return refused(why),
    };
    if manifest.arch != arch {
        return refused(format!("The runtime is built for {}, and this Mac is {arch}.", manifest.arch));
    }
    if manifest.cef != cef {
        return refused(format!("The runtime is CEF {}, and this app needs CEF {cef}.", manifest.cef));
    }
    let found = match bytes {
        Bytes::Hashed => read_folder(dir),
        Bytes::CoveredBySignature => list_folder(dir),
    };
    let found = match found {
        Ok(found) => found,
        Err(e) => return refused(format!("The runtime could not be read: {e}.")),
    };
    for (path, entry) in &manifest.files {
        match found.get(path) {
            None => return refused(format!("The runtime is missing {path}.")),
            Some(there) if bytes == Bytes::Hashed && there != entry => {
                return refused(format!("{path} in the runtime is not the file it was sealed with."))
            }
            Some(_) => {}
        }
    }
    if let Some(extra) = found.keys().find(|path| !manifest.files.contains_key(*path)) {
        return refused(format!("The runtime holds {extra}, which it was not sealed with."));
    }
    Status::Ready { cef: manifest.cef }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kehikot-web-runtime-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(FRAMEWORK).join("Libraries")).unwrap();
        fs::write(dir.join(FRAMEWORK).join("Chromium Embedded Framework"), b"framework").unwrap();
        fs::write(dir.join(FRAMEWORK).join("Libraries").join("libEGL.dylib"), b"egl").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("Chromium Embedded Framework", dir.join(FRAMEWORK).join("Current")).unwrap();
        dir
    }

    #[test]
    fn a_sealed_folder_is_ready() {
        let dir = folder("ready");
        seal(&dir, CEF, "aarch64").unwrap();
        assert_eq!(check(&dir, CEF, "aarch64"), Status::Ready { cef: CEF.into() });
    }

    #[test]
    fn no_folder_is_absent() {
        assert_eq!(check(Path::new("/nonexistent/kehikot-web-runtime"), CEF, "aarch64"), Status::Absent);
    }

    #[test]
    fn a_changed_byte_is_refused_by_name() {
        let dir = folder("changed");
        seal(&dir, CEF, "aarch64").unwrap();
        fs::write(dir.join(FRAMEWORK).join("Chromium Embedded Framework"), b"frameworK").unwrap();
        assert_eq!(
            check(&dir, CEF, "aarch64"),
            Status::Refused { why: format!("{FRAMEWORK}/Chromium Embedded Framework in the runtime is not the file it was sealed with.") }
        );
    }

    #[test]
    fn an_added_or_missing_file_is_refused() {
        let dir = folder("added");
        seal(&dir, CEF, "aarch64").unwrap();
        fs::write(dir.join(FRAMEWORK).join("Libraries").join("extra.dylib"), b"x").unwrap();
        assert!(matches!(check(&dir, CEF, "aarch64"), Status::Refused { why } if why.contains("extra.dylib") && why.contains("not sealed")));
        fs::remove_file(dir.join(FRAMEWORK).join("Libraries").join("extra.dylib")).unwrap();
        fs::remove_file(dir.join(FRAMEWORK).join("Libraries").join("libEGL.dylib")).unwrap();
        assert!(matches!(check(&dir, CEF, "aarch64"), Status::Refused { why } if why.contains("missing") && why.contains("libEGL.dylib")));
    }

    #[test]
    fn a_moved_link_is_refused() {
        let dir = folder("link");
        seal(&dir, CEF, "aarch64").unwrap();
        fs::remove_file(dir.join(FRAMEWORK).join("Current")).unwrap();
        std::os::unix::fs::symlink("/etc/hosts", dir.join(FRAMEWORK).join("Current")).unwrap();
        assert!(matches!(check(&dir, CEF, "aarch64"), Status::Refused { why } if why.contains("Current")));
    }

    #[test]
    fn another_architecture_or_version_is_refused() {
        let dir = folder("other");
        seal(&dir, CEF, "x86_64").unwrap();
        assert_eq!(check(&dir, CEF, "aarch64"), Status::Refused { why: "The runtime is built for x86_64, and this Mac is aarch64.".into() });
        seal(&dir, "1.0.0", "aarch64").unwrap();
        assert_eq!(check(&dir, CEF, "aarch64"), Status::Refused { why: format!("The runtime is CEF 1.0.0, and this app needs CEF {CEF}.") });
    }

    #[test]
    fn a_manifest_naming_a_path_outside_is_refused() {
        let text = r#"{"format":1,"cef":"1","arch":"aarch64","files":{"../outside":"link:x"}}"#;
        assert!(Manifest::from_json(text).unwrap_err().contains("../outside"));
        let text = r#"{"format":2,"cef":"1","arch":"aarch64","files":{}}"#;
        assert!(Manifest::from_json(text).unwrap_err().contains("format 2"));
    }

    #[test]
    fn inside_an_app_the_names_are_checked_and_the_bytes_left_to_the_signature() {
        let dir = folder("app");
        let contents = dir.join("Contents");
        fs::create_dir_all(contents.join("Resources")).unwrap();
        fs::rename(dir.join(FRAMEWORK), {
            fs::create_dir_all(contents.join("Frameworks")).unwrap();
            contents.join("Frameworks").join(FRAMEWORK)
        })
        .unwrap();
        assert_eq!(check_in_app(&contents, CEF, "aarch64"), Status::Absent);
        let sealed = Manifest { cef: CEF.into(), arch: "aarch64".into(), files: read_folder(&contents.join("Frameworks")).unwrap() };
        fs::write(contents.join(IN_APP_MANIFEST), sealed.to_json()).unwrap();
        assert_eq!(check_in_app(&contents, CEF, "aarch64"), Status::Ready { cef: CEF.into() });
        // A changed byte is the signature's to refuse, not this check's; a missing file is this check's.
        fs::write(contents.join("Frameworks").join(FRAMEWORK).join("Chromium Embedded Framework"), b"frameworK").unwrap();
        assert_eq!(check_in_app(&contents, CEF, "aarch64"), Status::Ready { cef: CEF.into() });
        fs::remove_file(contents.join("Frameworks").join(FRAMEWORK).join("Libraries").join("libEGL.dylib")).unwrap();
        assert!(matches!(check_in_app(&contents, CEF, "aarch64"), Status::Refused { why } if why.contains("libEGL.dylib")));
    }

    #[test]
    fn the_pin_is_the_engines() {
        let engine = include_str!("../../engine/Cargo.toml");
        assert!(engine.contains(&format!("cef = {{ version = \"={CEF}\"")), "web-runtime/engine/Cargo.toml pins another cef than CEF ({CEF})");
    }
}
