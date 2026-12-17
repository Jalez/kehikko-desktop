//! Where the host is, whether it is already up, how to start it, and — the part
//! this whole program exists for — how to make it stop.
//!
//! ## The measurement this file exists because of
//!
//! Eight module servers were found holding ports on this machine with nothing
//! left that had started them. Not a crash: an ordinary afternoon of closing a
//! browser tab. The tab was the only thing that looked like "the app", and
//! closing it stops nothing, because the servers were never the tab's to own.
//!
//! A window that owns a process is the whole difference between a workbench you
//! close and a workbench you close *and* a `lsof -i` afterwards.

use std::io::ErrorKind;
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

/// The API port of a host run from a checkout. The page is always this plus
/// one — `run.sh` computes it that way (`--port "$((PORT + 1))"`) and nothing
/// here is entitled to a different opinion about it.
pub const DEFAULT_API_PORT: u16 = 4180;

/// The one port of the bundled host. It serves the page AND `/host/*` there, so
/// there is no "plus one". Deliberately not 4180/4181: a person who also runs a
/// host from a checkout keeps it, and the app does not adopt it by accident.
pub const BUNDLED_PORT: u16 = 4170;

/// The sidecar's file name inside `Kehikot.app/Contents/MacOS/`. Tauri's
/// `bundle.externalBin` takes `binaries/kehikko-host-<target-triple>` at build
/// time and drops the triple when it copies the file into the bundle.
pub const SIDECAR: &str = "kehikko-host";

/// The name of the environment variable every module reads to decide who may
/// frame it. See `origin_value()` for what we put in it and why it is a list.
pub const ORIGIN_VAR: &str = "KEHIKOT_ORIGIN";

/// What we know about where to start the host, and how we came to know it.
pub struct Settings {
    pub dir: PathBuf,
    pub api_port: u16,
    /// Which of the three sources answered — said in the error page, because
    /// "the path is wrong" is useless without "and it came from here".
    pub source: String,
}

/// Which host this window runs.
pub enum Plan {
    /// A kehikko checkout, started with its `run.sh`: API on `api_port`, page on
    /// `api_port + 1`. What a developer runs, and what this app always did.
    Checkout(Settings),
    /// The host compiled into a single binary and shipped inside the app. One
    /// port for the page and the API. What a person who downloaded a release
    /// runs.
    Bundled { binary: PathBuf, port: u16 },
}

impl Plan {
    /// The port the window's page is served on.
    pub fn page_port(&self) -> u16 {
        match self {
            Plan::Checkout(s) => s.api_port + 1,
            Plan::Bundled { port, .. } => *port,
        }
    }

    /// The host's own port, where its API, its launch landing and its secret
    /// file (`launch.rs`) are: the page's port when bundled, one below it in a checkout.
    pub fn api_port(&self) -> u16 {
        match self {
            Plan::Checkout(s) => s.api_port,
            Plan::Bundled { port, .. } => *port,
        }
    }
}

/// Decide which host to run. In order:
///
///  1. A checkout somebody NAMED — `$KEHIKKO_HOST_DIR`, or `hostDir` in the
///     config file. Naming one is the only way to get dev mode, so a developer's
///     setup keeps working exactly as before, bundled host or not.
///  2. The bundled host, when this app carries one (a release build does).
///  3. `~/Projects/kehikko`, the old default guess — only reachable in a build
///     without a sidecar (`tauri dev`, `cargo run`), where it is what it always was.
pub fn plan() -> Plan {
    if let Some(settings) = named_checkout() {
        return Plan::Checkout(settings);
    }
    if let Some(binary) = sidecar() {
        return Plan::Bundled {
            binary,
            port: bundled_port(),
        };
    }
    Plan::Checkout(Settings {
        dir: home().join("Projects").join("kehikko"),
        api_port: port_from_env().unwrap_or(DEFAULT_API_PORT),
        source: "the default guess (~/Projects/kehikko)".into(),
    })
}

/// A checkout somebody named:
///
///  1. `$KEHIKKO_HOST_DIR` — for a second checkout, or a one-off.
///  2. `~/.config/kehikko-desktop/config.json`, `{"hostDir": "…", "apiPort": 4180}`.
///
/// Deliberately not compiled in: a shell whose host directory is a constant is
/// a shell that has to be rebuilt to be moved.
fn named_checkout() -> Option<Settings> {
    if let Ok(dir) = std::env::var("KEHIKKO_HOST_DIR") {
        if !dir.trim().is_empty() {
            return Some(Settings {
                dir: PathBuf::from(dir),
                api_port: port_from_env().unwrap_or(DEFAULT_API_PORT),
                source: "$KEHIKKO_HOST_DIR".into(),
            });
        }
    }

    let config = config_path();
    let text = std::fs::read_to_string(&config).ok()?;
    let dir = json_string(&text, "hostDir")?;
    if dir.trim().is_empty() {
        return None;
    }
    Some(Settings {
        dir: PathBuf::from(expand_tilde(&dir)),
        api_port: json_number(&text, "apiPort")
            .or_else(port_from_env)
            .unwrap_or(DEFAULT_API_PORT),
        source: config.display().to_string(),
    })
}

/// The bundled host, if this build carries one: next to our own executable.
fn sidecar() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let candidate = exe.parent()?.join(SIDECAR);
    candidate.is_file().then_some(candidate)
}

/// The bundled host's port: `$KEHIKKO_PORT`, then `"port"` in the config file,
/// then the port it was seated on last time (`kept_port`), then the first seat
/// in `HOST_PORTS` (`choose_port`).
fn bundled_port() -> u16 {
    if let Some(p) = std::env::var("KEHIKKO_PORT")
        .ok()
        .and_then(|v| v.trim().parse().ok())
    {
        return p;
    }
    if let Some(p) = std::fs::read_to_string(config_path())
        .ok()
        .and_then(|text| json_number(&text, "port"))
    {
        return p;
    }
    let avoid = registered_ports();
    kept_port(read_kept_port(), &avoid).unwrap_or_else(|| choose_port(&avoid, seat, ephemeral_port))
}

/// Where the port the bundled host was last seated on is kept: one number, beside the config file.
pub fn port_file() -> PathBuf {
    home().join(".config").join("kehikko-desktop").join("host-port")
}

fn read_kept_port() -> Option<u16> {
    std::fs::read_to_string(port_file()).ok()?.trim().parse().ok()
}

/// The port the bundled host was seated on last time, when it may be used again: never a
/// checkout's, never one a module's registration names now. Pure.
///
/// ## Why a restart comes back to it (Jalez/kehikko#691)
///
/// Every agent conversation running when Kehikot restarts holds its doors by address —
/// `http://127.0.0.1:<port>/mcp?kehikot-place=…` in the MCP config it was started with, and
/// the person's saved entries too. A host seated on another port after a restart leaves every
/// one of them pointing at nothing, and the conversations lose their place. So the port is not
/// chosen afresh on each launch: it is the one used before, and `bring_up` waits for it to be
/// released (`wait_for_seat`) rather than move on.
pub fn kept_port(kept: Option<u16>, avoid: &[u16]) -> Option<u16> {
    kept.filter(|p| *p != 0 && !CHECKOUT_PORTS.contains(p) && !avoid.contains(p))
}

/// Keep the port the bundled host answered on, for the next launch. Written only when it changed.
pub fn remember_port(port: u16) {
    if read_kept_port() == Some(port) {
        return;
    }
    let file = port_file();
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&file, format!("{port}\n"));
}

/// How long `bring_up` waits for the bundled host's port to be released before it says why it cannot start there.
pub const PORT_RELEASE_WAIT: Duration = Duration::from_secs(20);

/// Wait, at most `bound`, until `port` is free or holds a Kehikot host of this user (`seat`).
/// What was found last: `Seat::Taken` when the bound ran out. `seat` and `sleep` are injected:
/// pure for a test. The port's release sends no event, so it is asked every quarter second
/// while it waits; only at a start, and never longer than `bound`.
pub fn wait_for_seat(port: u16, bound: Duration, seat: impl Fn(u16) -> Seat, mut sleep: impl FnMut(Duration) -> Duration) -> Seat {
    let mut waited = Duration::ZERO;
    loop {
        let now = seat(port);
        if now != Seat::Taken || waited >= bound {
            return now;
        }
        waited += sleep(Duration::from_millis(250));
    }
}

/// What the window says when the bundled host's port was never released.
pub fn port_held_sentence(port: u16, waited: Duration) -> String {
    format!(
        "Port {port}, where Kehikot answered last time, is still held by another program after {} seconds, so Kehikot \
         did not start: on another port, every agent conversation started before would lose its connection to Kehikot. \
         Quit the program holding it (`lsof -nP -iTCP:{port} -sTCP:LISTEN` names it) and press Restart. To move Kehikot \
         for good, set {{\"port\": 4171}} in {}.",
        waited.as_secs(),
        config_path().display()
    )
}

/// The ports the bundled host may take, in order: 4170 first, then the rest of
/// 4170–4199. Module ports (the official list's run from about 7800 up, and a
/// module that moves takes the next free one after its own) are never in it.
/// 4180 and 4181 are skipped: they are a checkout's host (`DEFAULT_API_PORT`),
/// which this app does not adopt by accident.
pub const HOST_PORTS: std::ops::RangeInclusive<u16> = 4170..=4199;
const CHECKOUT_PORTS: [u16; 2] = [DEFAULT_API_PORT, DEFAULT_API_PORT + 1];

/// What is on a port, as far as choosing one goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seat {
    /// Nothing listening: start the host there.
    Free,
    /// A Kehikot host answers `/host/health` there: adopt it, as before.
    Host,
    /// Something else holds it: never show it as the app, never start there.
    Taken,
}

/// Which port the bundled host runs on. Pure: `seat` says what is on a port,
/// `os` asks the system for any free port.
///
/// The first port of `HOST_PORTS` (skipping a checkout's two and every port in
/// `avoid` — what this machine's module registrations name) that is free or
/// already has a Kehikot host on it. When every one is held by something else,
/// a port the system picks — those come from the ephemeral range, never a
/// module's. Only when even that fails, 4170, and the start says what holds it.
///
/// The case this exists for: the host must never sit on a module's port. A
/// module's port held by Kehikot's own page is a module that cannot start
/// there, and a container that reads "Something is answering … not JSON".
pub fn choose_port(avoid: &[u16], seat: impl Fn(u16) -> Seat, os: impl FnOnce() -> Option<u16>) -> u16 {
    for port in HOST_PORTS {
        if CHECKOUT_PORTS.contains(&port) || avoid.contains(&port) {
            continue;
        }
        match seat(port) {
            Seat::Free | Seat::Host => return port,
            Seat::Taken => {}
        }
    }
    os().filter(|p| !avoid.contains(p)).unwrap_or(BUNDLED_PORT)
}

/// What is on `port` right now. A listener is a host to adopt only when it
/// answers `/host/health` AND runs as this user (`owned_by_me`): anything that
/// answers 200 there would otherwise get the window, and with it the commands
/// the host's page is granted. On 4170, a listener that does not answer
/// `/host/health` is asked for two seconds before it is called something else:
/// a host that is still starting opens its port before it is healthy, and a
/// second host beside it would be the very thing this avoids. The rest of the
/// range is asked once, so a full range does not hold the window for a minute.
pub fn seat(port: u16) -> Seat {
    if !listening(port) {
        return Seat::Free;
    }
    let grace = if port == BUNDLED_PORT { 2 } else { 0 };
    let until = std::time::Instant::now() + Duration::from_secs(grace);
    loop {
        if healthy(port) {
            return if owned_by_me(port) { Seat::Host } else { Seat::Taken };
        }
        if std::time::Instant::now() >= until {
            return Seat::Taken;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// A free port the system chooses: bound, read and let go.
fn ephemeral_port() -> Option<u16> {
    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).ok()?;
    listener.local_addr().ok().map(|a| a.port())
}

/// The ports this machine's module registrations name (`http://127.0.0.1:<port>`
/// in `<machine dir>/modules/*.json`, or `$KEHIKOT_MODULES_DIR`). Read as text:
/// a port is all that is wanted from them.
fn registered_ports() -> Vec<u16> {
    let dir = std::env::var("KEHIKOT_MODULES_DIR")
        .ok()
        .filter(|d| !d.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join("Library").join("Application Support").join("Kehikot").join("modules"));
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut ports = Vec::new();
    for entry in entries.flatten() {
        if let Ok(text) = std::fs::read_to_string(entry.path()) {
            ports.extend(ports_in(&text));
        }
    }
    ports
}

/// Every port named as `127.0.0.1:<port>` or `localhost:<port>` in `text`. Pure.
pub fn ports_in(text: &str) -> Vec<u16> {
    let mut out = Vec::new();
    for host in ["127.0.0.1:", "localhost:"] {
        let mut rest = text;
        while let Some(at) = rest.find(host) {
            rest = &rest[at + host.len()..];
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(p) = digits.parse() {
                out.push(p);
            }
        }
    }
    out
}

/// The variable that tells a host we started where to ask for a restart.
///
/// A file rather than an exit code: the child we hold is Vite (`run.sh` ends in
/// `exec bunx vite`), and the API that knows an update needs a restart is a
/// grandchild whose exit nobody here sees. The host writes the file; the shell
/// watches for it. A host we did not start never gets the variable, so it never
/// offers a restart nothing would carry out.
pub const RESTART_VAR: &str = "KEHIKKO_RESTART_FILE";

/// The private port a host behind the shell's front listens on (`front.rs`).
/// Plumbing between this shell and the host, so a `KEHIKKO_` name.
pub const LISTEN_PORT_VAR: &str = "KEHIKKO_LISTEN_PORT";

/// Told to every host this shell starts: the window opens its page with the
/// launch code (`launch.rs`), so the host may hold its page to the session the
/// code gives (Jalez/kehikko#603, `launchRule`). A host this shell did not
/// start is not told, and keeps its page open as before.
pub const SHELL_LAUNCH_VAR: &str = "KEHIKKO_SHELL_LAUNCH";
/// Turns off the bundled host's allocator thread (mimalloc's "scavenger", in
/// Bun). It wakes once for nearly every wake of the host, idle included, and
/// memory settles at the same size without it. The allocator reads the variable only as
/// the process starts, so it has to be set here; the host then drops it
/// (`server/modules/allocatorEnv.ts` there), so nothing it starts inherits it.
/// A value this app was itself started with is kept.
pub const ALLOCATOR_VAR: &str = "MIMALLOC_SCAVENGER";

fn allocator_value(own: Option<std::ffi::OsString>) -> std::ffi::OsString {
    own.filter(|v| !v.is_empty()).unwrap_or_else(|| "0".into())
}

/// The shell's socket that says which caller is behind each connection it
/// passes on (`front.rs`, `server/base/front.ts` in the host).
pub const FRONT_RECORDS_VAR: &str = "KEHIKKO_FRONT_RECORDS";

/// Where a host behind the front listens, and where it asks who called.
pub struct Behind {
    pub listen: u16,
    pub records: PathBuf,
}

/// The front's records socket: in the machine directory, beside the host's
/// own state (`~/Library/Application Support/Kehikot/`). A short name: a Unix
/// socket's path is limited to about a hundred bytes.
pub fn front_socket() -> PathBuf {
    // A scratch build on spare ports names its own, so it never takes the running app's.
    if let Some(path) = std::env::var_os(FRONT_RECORDS_VAR).filter(|p| !p.is_empty()) {
        return PathBuf::from(path);
    }
    home().join("Library/Application Support/Kehikot/front.sock")
}

/// The variable that tells the host which app it runs in, so the host's own
/// log (`host.log`) says it on its start line. The version is the tag's,
/// stamped into `Cargo.toml` at release (`release.yml`).
pub const APP_VERSION_VAR: &str = "KEHIKKO_APP_VERSION";

pub fn restart_file() -> PathBuf {
    home()
        .join(".config")
        .join("kehikko-desktop")
        .join("restart-request")
}

pub fn config_path() -> PathBuf {
    home()
        .join(".config")
        .join("kehikko-desktop")
        .join("config.json")
}

fn port_from_env() -> Option<u16> {
    std::env::var("KEHIKKO_API_PORT").ok()?.trim().parse().ok()
}

fn home() -> PathBuf {
    std::env::var("HOME").map(PathBuf::from).unwrap_or_default()
}

fn expand_tilde(p: &str) -> String {
    if let Some(rest) = p.strip_prefix("~/") {
        return home().join(rest).display().to_string();
    }
    p.to_string()
}

/// A five-line reader for a two-key file. A JSON crate would be a dependency
/// carried for one object with two fields; if this file ever grows a third
/// shape, take the dependency then.
fn json_string(text: &str, key: &str) -> Option<String> {
    let at = text.find(&format!("\"{key}\""))?;
    let rest = &text[at + key.len() + 2..];
    let colon = rest.find(':')?;
    let open = rest[colon..].find('"')? + colon + 1;
    let close = rest[open..].find('"')? + open;
    Some(rest[open..close].to_string())
}

fn json_number(text: &str, key: &str) -> Option<u16> {
    let at = text.find(&format!("\"{key}\""))?;
    let rest = &text[at + key.len() + 2..];
    let colon = rest.find(':')? + 1;
    let digits: String = rest[colon..]
        .chars()
        .skip_while(|c| c.is_whitespace())
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

/// Why a directory cannot be started, in the words the person needs. Every
/// variant names the fix, because "cannot start host" alone sends someone to
/// read this source.
pub enum Refusal {
    NoDirectory(PathBuf),
    NoScript(PathBuf),
    NotExecutable(PathBuf),
}

impl Refusal {
    pub fn sentence(&self) -> String {
        match self {
            Refusal::NoDirectory(p) => format!("There is no directory at {}.", p.display()),
            Refusal::NoScript(p) => format!(
                "{} exists, but has no run.sh in it — so it is probably not the Kehikot host.",
                p.display()
            ),
            Refusal::NotExecutable(p) => format!(
                "{} is not executable. `chmod +x` it and reopen this window.",
                p.display()
            ),
        }
    }
}

/// A directory is startable when it holds an executable `run.sh`. Nothing here
/// takes a command line: a configuration file that names a shell command is a
/// place to write shell, which is a much larger thing to put on a machine than
/// a path to a script somebody can go and read. The host's own `launch.ts`
/// argues this for modules; the same argument applies one level up.
pub fn startable(dir: &Path) -> Result<PathBuf, Refusal> {
    if !dir.is_dir() {
        return Err(Refusal::NoDirectory(dir.to_path_buf()));
    }
    let script = dir.join("run.sh");
    if !script.is_file() {
        return Err(Refusal::NoScript(dir.to_path_buf()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = script
            .metadata()
            .map(|m| m.permissions().mode())
            .unwrap_or(0);
        if mode & 0o111 == 0 {
            return Err(Refusal::NotExecutable(script));
        }
    }
    Ok(script)
}

/// Is something already answering on that port?
///
/// This is the difference between a shell that can be opened while you are
/// already working and one that fights you for 4181. A host that is already up
/// is *adopted*: not started, and — this is the important half — not stopped on
/// quit either. We only ever kill what we started.
pub fn listening(port: u16) -> bool {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    match TcpStream::connect_timeout(&addr, Duration::from_millis(300)) {
        Ok(_) => true,
        Err(e) => !matches!(e.kind(), ErrorKind::ConnectionRefused | ErrorKind::TimedOut),
    }
}

/// Whether whatever listens on `port` runs as this user.
///
/// ## Why
///
/// The window adopts a host it finds on its port, and shows its page with the
/// shell's commands granted to that origin. On a Mac shared by several people,
/// another person's Kehikot — or any program that learned to answer
/// `/host/health` — on 4170 would otherwise become this person's workbench.
/// A loopback port says nothing about who is behind it; the owner of the
/// listening process does.
///
/// ## How
///
/// `lsof -nP -iTCP:<port> -sTCP:LISTEN -Fu` lists the listeners' user ids. A
/// user who is not root cannot see another user's sockets on macOS, so a
/// port held by someone else lists nobody — and nobody is not this user. It
/// fails closed: no `lsof`, an error, or a timeout is "not mine". Bounded to
/// two seconds; asked only when something already answered on the port, from
/// the thread that starts the host, never the main thread.
///
/// A proof from the host itself (an HMAC of a launch secret this app hands it)
/// would be stronger and needs a host that holds one; until then, the owner.
pub fn owned_by_me(port: u16) -> bool {
    #[cfg(unix)]
    {
        let me = unsafe { libc::getuid() };
        match listener_uids(port) {
            Some(uids) => all_mine(&uids, me),
            None => false,
        }
    }
    #[cfg(not(unix))]
    {
        let _ = port;
        false
    }
}

/// True when there is at least one listener and every one is `me`. Pure.
pub fn all_mine(uids: &[u32], me: u32) -> bool {
    !uids.is_empty() && uids.iter().all(|u| *u == me)
}

/// The user ids in `lsof -F u` output: the lines that are `u<digits>`. Pure.
pub fn lsof_uids(text: &str) -> Vec<u32> {
    let mut out: Vec<u32> = text
        .lines()
        .filter_map(|l| l.strip_prefix('u'))
        .filter_map(|n| n.trim().parse().ok())
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

#[cfg(unix)]
fn listener_uids(port: u16) -> Option<Vec<u32>> {
    let mut child = Command::new("/usr/sbin/lsof")
        .args(["-nP", &format!("-iTCP:{port}"), "-sTCP:LISTEN", "-Fu"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut text = String::new();
    use std::io::Read;
    child.stdout.take()?.read_to_string(&mut text).ok()?;
    Some(lsof_uids(&text))
}

/// What we put in `KEHIKOT_ORIGIN`, and why it is four values rather than one.
///
/// Every module composes its own frame policy from this:
///
/// ```text
/// frame-ancestors 'self' ${process.env.KEHIKOT_ORIGIN ?? 'http://127.0.0.1:4181 http://localhost:4181'}
/// ```
///
/// Note the `??`: setting this variable REPLACES the default rather than adding
/// to it. So a shell that set only its own origin would silently break the
/// browser tab — every container blank, in a window nobody was looking at,
/// for whoever opened <http://127.0.0.1:4181> next. The browser origins are
/// therefore carried along.
///
/// The `tauri://` and `http://tauri.localhost` entries cover the case where a
/// window loads a page Tauri itself serves. A window pointed at the host's own
/// http origin does not need them — its origin *is* `http://127.0.0.1:4181` —
/// but a future window that frames anything from the app's own protocol does,
/// and a variable that is right in both cases is cheaper than one that is right
/// today.
pub fn origin_value(page_port: u16) -> String {
    format!(
        "tauri://localhost http://tauri.localhost http://127.0.0.1:{p} http://localhost:{p}",
        p = page_port
    )
}

/// Start `run.sh`, in its own process group.
///
/// ## Why the process group, and not the child pid
///
/// `run.sh` ends in `exec bunx vite`. `exec` replaces the shell's image, so the
/// trap the script installed to kill its API child is gone the moment Vite
/// starts, and the API — `bun run server/server.ts` — is a child of a process
/// that no longer knows it exists. Kill the pid we hold and Vite dies while bun
/// keeps 4180 and every module the host started keeps its port. That is the
/// orphan, reproduced exactly.
///
/// So we put the whole tree in a fresh process group and signal the group. It
/// costs one line and it is the only version of this that leaves nothing
/// behind.
pub fn start(dir: &Path, script: &Path, api_port: u16) -> std::io::Result<Child> {
    let mut cmd = Command::new(script);
    cmd.current_dir(dir)
        .env("PORT", api_port.to_string())
        .env("PATH", launch_path())
        .env(ORIGIN_VAR, origin_value(api_port + 1))
        .env(RESTART_VAR, restart_file())
        .env(APP_VERSION_VAR, env!("CARGO_PKG_VERSION"))
        .env(SHELL_LAUNCH_VAR, "1")
        .envs(crate::network::for_host())
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    cmd.spawn()
}

/// Start the bundled host, in its own process group for the same reason as
/// `start` — it starts modules, and they must go when it goes.
///
/// It runs from the home directory: it has no checkout to stand in, and keeps
/// nothing relative to its working directory (project data lives under each
/// project's `.kehikot/`). `PATH` is still augmented: the host itself needs no
/// toolchain, but the modules it starts are checkouts run with bun and git.
///
/// Both starts carry the work network (`network::for_host`): the system's
/// proxy, loopback always kept out of it, and the system's certificates.
pub fn start_sidecar(binary: &Path, port: u16, behind: Option<&Behind>) -> std::io::Result<Child> {
    let mut cmd = Command::new(binary);
    cmd.current_dir(home())
        .env("PORT", port.to_string())
        .env("PATH", launch_path())
        .env(ORIGIN_VAR, origin_value(port))
        .env(RESTART_VAR, restart_file())
        .env(APP_VERSION_VAR, env!("CARGO_PKG_VERSION"))
        .env(SHELL_LAUNCH_VAR, "1")
        .env(ALLOCATOR_VAR, allocator_value(std::env::var_os(ALLOCATOR_VAR)))
        .envs(crate::network::for_host())
        .stdin(Stdio::null())
        // Read by `ready::watch`, which passes every line on to our stdout and
        // listens for the host saying it is up.
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    // Behind the shell's front (`front.rs`): it listens on a private port, and
    // `PORT` stays the public one every address it gives out names.
    if let Some(behind) = behind {
        cmd.env(LISTEN_PORT_VAR, behind.listen.to_string()).env(FRONT_RECORDS_VAR, &behind.records);
    }

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    cmd.spawn()
}

/// Does `GET /host/health` answer 200 on that port?
///
/// The bundled host's readiness signal. Listening is not enough for it: the
/// port opens before the host has finished starting, and a page loaded then is
/// a page that has to be reloaded. Twelve lines of HTTP/1.0 rather than an
/// HTTP client, for one status line.
pub fn healthy(port: u16) -> bool {
    healthy_at(port, port)
}

/// `healthy`, asked on `port` in the name of `named`: a host behind the front
/// listens privately and answers only to its public name (its `Host` rule).
pub fn healthy_at(port: u16, named: u16) -> bool {
    use std::io::{Read, Write};
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(300)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let request = format!(
        "GET /host/health HTTP/1.0\r\nHost: 127.0.0.1:{named}\r\nConnection: close\r\n\r\n"
    );
    if stream.write_all(request.as_bytes()).is_err() {
        return false;
    }
    let mut head = [0u8; 32];
    let n = stream.read(&mut head).unwrap_or(0);
    let line = String::from_utf8_lossy(&head[..n]);
    let mut words = line.split_whitespace();
    words.next().is_some_and(|v| v.starts_with("HTTP/")) && words.next() == Some("200")
}

/// A `PATH` that can actually find `bun`.
///
/// ## The failure this exists for
///
/// An app launched from Finder does not inherit your shell. It gets
/// `/usr/bin:/bin:/usr/sbin:/sbin` and nothing else — none of `.zprofile`,
/// none of `.zshrc`, none of whatever put `~/.bun/bin` on your path. `run.sh`
/// ends in `exec bunx vite`, so the whole thing dies on:
///
/// ```text
/// ./run.sh: line 130: exec: bunx: not found
/// ```
///
/// Reproduced exactly by running `run.sh` with that minimal `PATH`. It is the
/// difference between a shell that works when you launch it from a terminal —
/// where every developer tests it — and one that never starts when a person
/// clicks the icon, which is the only way it will actually be used.
///
/// So the usual homes for a per-user toolchain are prepended to whatever we
/// were given. Prepended rather than replacing, because a person with a
/// deliberately arranged environment should keep it; and additive rather than
/// clever, because sourcing somebody's shell profile to find out means running
/// their shell profile, which is a much larger promise than finding a binary.
fn launch_path() -> String {
    let inherited = std::env::var("PATH").unwrap_or_default();
    let home = std::env::var("HOME").unwrap_or_default();

    let mut parts: Vec<String> = Vec::new();
    if !home.is_empty() {
        parts.push(format!("{home}/.bun/bin"));
        parts.push(format!("{home}/.local/bin"));
        parts.push(format!("{home}/.cargo/bin"));
        parts.push(format!("{home}/.nvm/current/bin"));
    }
    parts.push("/opt/homebrew/bin".into());
    parts.push("/usr/local/bin".into());

    // Keep only what is actually there, so the variable stays readable in a log.
    let mut path: Vec<String> = parts
        .into_iter()
        .filter(|p| Path::new(p).is_dir())
        .collect();

    for existing in inherited.split(':').filter(|p| !p.is_empty()) {
        if !path.iter().any(|p| p == existing) {
            path.push(existing.to_string());
        }
    }
    path.join(":")
}

/// Is there a `bun` on the path we are about to hand `run.sh`?
///
/// Checked before spawning, because the alternative is a two-minute wait for a
/// port that was never going to open. A missing toolchain is a sentence, not a
/// timeout.
pub fn finds_bun() -> Option<PathBuf> {
    for dir in launch_path().split(':') {
        let candidate = Path::new(dir).join("bun");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Signal the group we started: TERM, a grace period, then KILL.
///
/// Safe to call twice, and safe to call from a signal handler — `killpg` is
/// async-signal-safe, which is why the terminal-interrupt path calls this one
/// rather than anything that allocates.
#[cfg(unix)]
pub fn stop_group(pgid: i32) {
    unsafe {
        libc::killpg(pgid, libc::SIGTERM);
    }
}

#[cfg(unix)]
pub fn kill_group(pgid: i32) {
    unsafe {
        libc::killpg(pgid, libc::SIGKILL);
    }
}

#[cfg(test)]
mod port_tests {
    use super::*;

    #[test]
    fn takes_4170_when_free() {
        assert_eq!(choose_port(&[], |_| Seat::Free, || Some(50000)), 4170);
    }

    #[test]
    fn adopts_a_host_already_on_4170() {
        assert_eq!(choose_port(&[], |p| if p == 4170 { Seat::Host } else { Seat::Free }, || None), 4170);
    }

    #[test]
    fn moves_up_the_range_past_something_else() {
        assert_eq!(choose_port(&[], |p| if p == 4170 { Seat::Taken } else { Seat::Free }, || None), 4171);
    }

    #[test]
    fn skips_a_checkouts_ports_and_registered_ones() {
        let seat = |p: u16| if p < 4180 { Seat::Taken } else { Seat::Free };
        assert_eq!(choose_port(&[], seat, || None), 4182);
        assert_eq!(choose_port(&[4182, 4183], seat, || None), 4184);
    }

    #[test]
    fn never_a_module_port_when_the_range_is_full() {
        // The whole range held: the system's choice, never a port a module names.
        assert_eq!(choose_port(&[], |_| Seat::Taken, || Some(53111)), 53111);
        assert_eq!(choose_port(&[8010], |_| Seat::Taken, || Some(8010)), BUNDLED_PORT);
        for p in choose_port_candidates() {
            assert!(!(7800..=9100).contains(&p));
        }
    }

    /// Jalez/kehikko#691: a restart comes back to the port it answered on, so every agent
    /// conversation's doors still point at Kehikot.
    #[test]
    fn a_restart_comes_back_to_the_port_it_had() {
        assert_eq!(kept_port(Some(4171), &[]), Some(4171));
        assert_eq!(kept_port(None, &[]), None);
        // Never a checkout's port, nor one a module's registration names now.
        assert_eq!(kept_port(Some(DEFAULT_API_PORT), &[]), None);
        assert_eq!(kept_port(Some(4171), &[4171]), None);
    }

    #[test]
    fn waits_for_the_port_to_be_released_instead_of_moving() {
        let asked = std::cell::Cell::new(0);
        let seat = |_p: u16| {
            asked.set(asked.get() + 1);
            if asked.get() < 4 { Seat::Taken } else { Seat::Free }
        };
        assert_eq!(wait_for_seat(4170, PORT_RELEASE_WAIT, seat, |pause| pause), Seat::Free);
        assert_eq!(asked.get(), 4);
        // A host of this user that comes up there is taken as it is.
        assert_eq!(wait_for_seat(4170, PORT_RELEASE_WAIT, |_| Seat::Host, |pause| pause), Seat::Host);
    }

    #[test]
    fn says_why_when_the_port_is_never_released() {
        let mut waited = Duration::ZERO;
        let found = wait_for_seat(4170, Duration::from_secs(2), |_| Seat::Taken, |pause| {
            waited += pause;
            pause
        });
        assert_eq!(found, Seat::Taken);
        assert_eq!(waited, Duration::from_secs(2));
        let said = port_held_sentence(4170, Duration::from_secs(2));
        assert!(said.contains("Port 4170"));
        assert!(said.contains("lsof -nP -iTCP:4170"));
        assert!(said.contains("press Restart"));
    }

    fn choose_port_candidates() -> Vec<u16> {
        HOST_PORTS.collect()
    }

    #[test]
    fn a_listener_is_mine_only_when_every_one_is() {
        assert!(all_mine(&[501], 501));
        assert!(!all_mine(&[502], 501));
        assert!(!all_mine(&[501, 502], 501));
        // Nobody visible: another user's socket, or no lsof. Never mine.
        assert!(!all_mine(&[], 501));
    }

    #[test]
    fn reads_user_ids_from_lsof() {
        assert_eq!(lsof_uids("p812\nu501\nf23\np900\nu501\nf7\n"), vec![501]);
        assert_eq!(lsof_uids("p1\nu0\nf3\np2\nu502\n"), vec![0, 502]);
        assert!(lsof_uids("").is_empty());
        assert!(lsof_uids("p12\nf3\nuser\n").is_empty());
    }

    /// Our own listener is ours. Binds an OS-assigned port, never a fixed one.
    #[cfg(target_os = "macos")]
    #[test]
    fn our_own_listener_is_ours() {
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(owned_by_me(port));
        drop(listener);
        assert!(!owned_by_me(port), "nobody listening is not mine");
    }

    #[test]
    fn reads_ports_from_registrations() {
        let text = r#"{ "id": "kehikot.claude", "url": "http://127.0.0.1:8011", "dir": "/x" }"#;
        assert_eq!(ports_in(text), vec![8011]);
        assert_eq!(ports_in("url: http://localhost:7920\n"), vec![7920]);
        assert!(ports_in("{}").is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_allocator_thread_is_off_unless_the_app_was_told_otherwise() {
        assert_eq!(allocator_value(None), "0");
        assert_eq!(allocator_value(Some("".into())), "0");
        assert_eq!(allocator_value(Some("1".into())), "1");
    }
}
