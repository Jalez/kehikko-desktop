//! The host's public port, held by this shell across host restarts.
//!
//! ## The failure this exists for
//!
//! Every agent session reaches Kehikot through doors on the host's public port
//! (4170). When the host restarted, that port was closed for the seconds the
//! new host took to come up, and Claude Code does not reconnect an HTTP MCP
//! server after a connection fails: the session lost its doors (`kehikko`,
//! `notes`, `source`, …) for the rest of its life (Jalez/kehikko#748).
//!
//! So this shell holds the port itself, on 127.0.0.1 and ::1, and passes each
//! connection on, byte for byte, to the port the host actually listens on
//! (`KEHIKKO_LISTEN_PORT`). While no host answers — a restart, a crash — a new
//! connection is held, up to `HOLD`, until one does. Bytes are passed on
//! untouched: `Host`, `Origin`, SSE and WebSocket reach the host exactly as
//! sent, so every rule the host decides by headers is unchanged.
//!
//! (A spike first tried handing the bound socket to the host instead: Bun's
//! `Bun.serve` ignores an inherited listener — `fd` is ignored, `unix:
//! /dev/fd/N` is refused — so the connection is passed on here.)
//!
//! ## Who called: the record
//!
//! The host names a caller by the process at the other end of its connection
//! (`server/base/callers.ts`). Through this shell that is always the shell —
//! which the host counts as Kehikot itself — so the shell keeps a record of
//! each connection it passes on: its own end towards the host (the port the
//! host sees as the caller's) → the caller's port. The record is written
//! BEFORE the first byte is passed on, keyed by that connection, and taken out
//! when it closes. The host asks for it over a Unix socket
//! (`KEHIKKO_FRONT_RECORDS`), one line asked, one line answered: a port, or
//! `-` for a connection the shell holds no record of — which the host takes as
//! an unknown caller, never as the shell.

//! ## Every failure is said
//!
//! A connection the front does not pass on is said in `app.log` (`Why::Front`): an `accept` that failed, a caller
//! told Kehikot is busy, a hold that ran out, a thread that could not be made. Tonight's three minutes of
//! `ECONNRESET` and empty replies left no line anywhere, so its cause could only be narrowed. They are counted
//! (`Notes`) and said at most once per `SAY_EVERY` with the counts, so a storm is one line, not thousands. A thread
//! that cannot be made is never a panic: the caller is told in HTTP, as when busy.

//! ## A fixed few threads, whatever is open
//!
//! Every agent session holds about one connection per MCP door through here, most of them event streams that stay open
//! for the session's life: a few dozen sessions are well over a thousand connections. A thread per direction of each
//! held 1178 threads for about 1150 connections (2026-12-16), each with its stack, and a thread that could not be made
//! refused a caller. The connections are now tasks on one small runtime (`IO_THREADS`): accepting, holding while no
//! host answers, passing bytes both ways and refusing are all waits on sockets, never a thread each.

use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::atomic::{AtomicU16, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// How long a connection that arrives while no host answers is held.
pub const HOLD: Duration = Duration::from_secs(30);

/// How often a held connection tries the host again.
const RETRY: Duration = Duration::from_millis(100);

/// Connections passed on at once. Every agent session keeps a few keep-alive
/// connections and an event stream per door it has, so a dozen sessions at work
/// hold hundreds (#795: 150 on a quiet machine). Past it a new connection is not
/// dropped — that was an `ECONNRESET` for a call the host would have answered —
/// but told in HTTP that Kehikot is busy, and when to try again (`busy`).
pub const MOST: usize = 4096;

/// The most connections that may wait in the host's accept queue at once. macOS holds 128 (`kern.ipc.somaxconn`) and
/// RESETS what comes past it: a restarted host whose event loop was held for 300 ms while 69 agent sessions reconnected
/// their 1373 doors reset all but 128 at a time, and a session whose `tools/list` was among them lost the door's tools
/// until the person typed `/mcp reconnect` (host issue 801, 2026-12-17). The rest wait here, where nothing is lost.
/// Below 128, so what reaches the host past the front (the shell's own looks, a probe) still fits.
pub const QUEUED_MOST: usize = 96;

/// So many connections made and not known to be taken: the host is asked whether it took them (`prove`). Half of
/// `QUEUED_MOST`, so with a host that answers no connection ever waits for it.
const PROVE_AT: usize = QUEUED_MOST / 2;

/// The threads that carry every connection the front passes on, however many are open.
pub const IO_THREADS: usize = 2;

/// How long a caller told Kehikot is restarting or busy is asked to wait, in seconds.
pub const RETRY_AFTER_S: u64 = 5;

/// What the front failed to pass on is said at most this often, with the counts since the last line.
pub const SAY_EVERY: Duration = Duration::from_secs(10);

/// After an `accept` that failed, the next waits this long first, doubling to `ACCEPT_BACKOFF_MOST`: an error that
/// repeats (out of file descriptors) must not spin a core while it lasts.
const ACCEPT_BACKOFF_LEAST: Duration = Duration::from_millis(5);
const ACCEPT_BACKOFF_MOST: Duration = Duration::from_secs(1);

/// What the front could not pass on, counted by kind, and said in `app.log` at most every `SAY_EVERY`.
pub struct Notes {
    held: Mutex<NotesHeld>,
    say: Box<dyn Fn(&str) + Send + Sync>,
}

struct NotesHeld {
    counts: BTreeMap<&'static str, u64>,
    /// The last detail of each kind (an error's words), said beside its count.
    detail: BTreeMap<&'static str, String>,
    last: Option<Instant>,
}

impl Notes {
    pub fn new(say: impl Fn(&str) + Send + Sync + 'static) -> Notes {
        Notes { held: Mutex::new(NotesHeld { counts: BTreeMap::new(), detail: BTreeMap::new(), last: None }), say: Box::new(say) }
    }

    /// One more of `kind`; said now when nothing was said for `SAY_EVERY`, else with the next line.
    pub fn note(&self, kind: &'static str, detail: &str) {
        let line = {
            let mut held = self.held.lock().unwrap_or_else(|e| e.into_inner());
            *held.counts.entry(kind).or_insert(0) += 1;
            if !detail.is_empty() {
                held.detail.insert(kind, detail.chars().take(120).collect());
            }
            let due = held.last.map(|at| at.elapsed() >= SAY_EVERY).unwrap_or(true);
            if !due {
                return;
            }
            Self::take(&mut held)
        };
        if let Some(line) = line {
            (self.say)(&line);
        }
    }

    /// What is counted and not said yet, said now (the front's clock calls this every `SAY_EVERY`).
    pub fn flush(&self) {
        let line = Self::take(&mut self.held.lock().unwrap_or_else(|e| e.into_inner()));
        if let Some(line) = line {
            (self.say)(&line);
        }
    }

    fn take(held: &mut NotesHeld) -> Option<String> {
        if held.counts.is_empty() {
            return None;
        }
        let words: Vec<String> = held
            .counts
            .iter()
            .map(|(kind, n)| match held.detail.get(kind) {
                Some(d) => format!("{n} {kind} ({d})"),
                None => format!("{n} {kind}"),
            })
            .collect();
        held.counts.clear();
        held.detail.clear();
        held.last = Some(Instant::now());
        Some(format!("not passed on to the host: {}", words.join("; ")))
    }
}

/// The shell's records, by its own end's port towards the host.
#[derive(Default)]
pub struct Records(Mutex<HashMap<u16, u16>>);

impl Records {
    pub fn put(&self, ours: u16, caller: u16) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).insert(ours, caller);
    }
    pub fn take(&self, ours: u16) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).remove(&ours);
    }
    pub fn get(&self, ours: u16) -> Option<u16> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).get(&ours).copied()
    }
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).len()
    }
}

/// The answer to one line asked of the records socket. Pure.
pub fn answer(records: &Records, asked: &str) -> String {
    match asked.trim().parse::<u16>().ok().and_then(|port| records.get(port)) {
        Some(caller) => format!("{caller}\n"),
        None => "-\n".to_string(),
    }
}

/// What may be waiting in the host's accept queue. A place is taken before a connection to the host is made and given
/// back when it could not be made, or when the host is known to have taken it: nothing tells a client that its
/// connection was accepted, but the queue is first in, first out, so an answer to a request made after it does (`prove`).
/// Nothing a caller sent is ever sent twice.
struct Queue {
    places: tokio::sync::Semaphore,
    made: Mutex<Made>,
}

#[derive(Default)]
struct Made {
    /// Connections made and not known to be taken.
    waiting: usize,
    /// Which host they wait at: one more at every `up`, so an answer from the one before settles nothing.
    host: u64,
    /// A `prove` runs.
    proving: bool,
}

impl Queue {
    fn new() -> Queue {
        Queue { places: tokio::sync::Semaphore::new(QUEUED_MOST), made: Mutex::new(Made::default()) }
    }

    fn made(&self) -> std::sync::MutexGuard<'_, Made> {
        self.made.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A new host listens: nothing waits at it yet.
    fn fresh(&self) {
        let mut made = self.made();
        made.host += 1;
        self.places.add_permits(std::mem::take(&mut made.waiting));
    }

    /// A connection was made, keeping its place. Whether it is time to ask the host, and nobody does.
    fn add(&self) -> bool {
        let mut made = self.made();
        made.waiting += 1;
        let ask = made.waiting >= PROVE_AT && !made.proving;
        made.proving |= ask;
        ask
    }

    /// What waits now, for a `prove` to settle: the host, and how many. None, and the proving is over, when few do.
    fn due(&self) -> Option<(u64, usize)> {
        let mut made = self.made();
        made.proving = made.waiting >= PROVE_AT;
        made.proving.then_some((made.host, made.waiting))
    }

    /// The host `host` took `n` of what waited.
    fn taken(&self, host: u64, n: usize) {
        let mut made = self.made();
        if made.host == host {
            made.waiting -= n;
            self.places.add_permits(n);
        }
    }
}

/// The public port, held.
pub struct Front {
    /// The port held.
    public: u16,
    queue: Queue,
    /// Where the host listens now; 0 while none does.
    backend: AtomicU16,
    pub records: Records,
    open: AtomicUsize,
    /// `MOST`, or fewer in a test.
    most: AtomicUsize,
    /// What could not be passed on, said in `app.log`.
    pub notes: Arc<Notes>,
    /// Where every connection runs (`IO_THREADS`).
    io: tokio::runtime::Runtime,
}

impl Front {
    /// Hold `port` on both loopback addresses and answer the records at
    /// `socket`. Both addresses or neither: a frame's `*.localhost` address
    /// reaches `::1` first on macOS, and a front on one of them would leave the
    /// other to whatever else takes it.
    pub fn open(port: u16, socket: &Path) -> std::io::Result<Arc<Front>> {
        // Tests that listen use open_saying. Keep test messages out of the person's app.log.
        #[cfg(test)]
        let say = |_: &str| {};
        #[cfg(not(test))]
        let say = |line: &str| crate::applog::say(crate::applog::Why::Front, line);
        say(&open_files_said(raise_open_files()));
        Front::open_saying(port, socket, say)
    }

    /// `open`, saying what it could not pass on with `say` (a test listens).
    pub fn open_saying(port: u16, socket: &Path, say: impl Fn(&str) + Send + Sync + 'static) -> std::io::Result<Arc<Front>> {
        let v4 = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))?;
        let v6 = TcpListener::bind(SocketAddr::from((Ipv6Addr::LOCALHOST, port)))?;
        let records = bind_records(socket)?;
        let io = tokio::runtime::Builder::new_multi_thread().worker_threads(IO_THREADS).thread_name("front-io").enable_io().enable_time().build()?;
        let mut listeners = Vec::new();
        for listener in [v4, v6] {
            listener.set_nonblocking(true)?;
            let _inside = io.enter();
            listeners.push(tokio::net::TcpListener::from_std(listener)?);
        }
        let front = Arc::new(Front {
            public: port,
            queue: Queue::new(),
            backend: AtomicU16::new(0),
            records: Records::default(),
            open: AtomicUsize::new(0),
            most: AtomicUsize::new(MOST),
            notes: Arc::new(Notes::new(say)),
            io,
        });
        let clock = Arc::downgrade(&front.notes);
        std::thread::spawn(move || loop {
            std::thread::sleep(SAY_EVERY);
            match clock.upgrade() {
                Some(notes) => notes.flush(),
                None => return,
            }
        });
        for listener in listeners {
            front.io.spawn(accept(front.clone(), listener));
        }
        let answering = front.clone();
        std::thread::spawn(move || {
            for stream in records.incoming().flatten() {
                answer_one(&answering.records, stream);
            }
        });
        Ok(front)
    }

    /// The host listens on `port` now: held connections go to it.
    pub fn up(&self, port: u16) {
        self.queue.fresh();
        self.backend.store(port, Ordering::SeqCst);
    }

    /// No host answers now (it is being stopped): new connections are held.
    pub fn down(&self) {
        self.backend.store(0, Ordering::SeqCst);
    }

    pub fn backend(&self) -> u16 {
        self.backend.load(Ordering::SeqCst)
    }

    #[cfg(test)]
    pub fn set_most(&self, most: usize) {
        self.most.store(most, Ordering::SeqCst);
    }
}

/// How many files the front may hold open at once, at most, whatever the system allows: two per connection it passes on,
/// so 32768 is 16384 connections, four times `MOST`.
pub const OPEN_FILES_WANTED: u64 = 32_768;

/// The soft limit on open files, raised as far towards `OPEN_FILES_WANTED` as the hard limit and the system allow: the
/// limit before and after, or the error. An app started by launchd gets a soft limit of 256 (`launchctl limit maxfiles`)
/// whatever the hard limit is, and nothing raised it: past it, every connection the front took failed with
/// `Too many open files`, and every caller was refused for as long as that lasted (2026-12-16, 10:28).
pub fn raise_open_files() -> Result<(u64, u64), String> {
    unsafe {
        let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) != 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let before = limit.rlim_cur;
        let mut want = OPEN_FILES_WANTED.min(limit.rlim_max).min(per_process_most().unwrap_or(OPEN_FILES_WANTED));
        if want <= before {
            return Ok((before, before));
        }
        /* macOS refuses a soft limit above what it allows a process (`kern.maxfilesperproc`), and some versions above
           OPEN_MAX (10240): tried lower until one is taken. */
        loop {
            limit.rlim_cur = want;
            if libc::setrlimit(libc::RLIMIT_NOFILE, &limit) == 0 {
                return Ok((before, want));
            }
            if want <= before.max(1024) {
                return Err(format!("stayed at {before}: {}", std::io::Error::last_os_error()));
            }
            want /= 2;
        }
    }
}

/// `kern.maxfilesperproc`, on macOS.
fn per_process_most() -> Option<u64> {
    #[cfg(target_os = "macos")]
    unsafe {
        let mut value: libc::c_int = 0;
        let mut size = std::mem::size_of::<libc::c_int>();
        let name = b"kern.maxfilesperproc\0";
        if libc::sysctlbyname(name.as_ptr() as *const libc::c_char, &mut value as *mut _ as *mut libc::c_void, &mut size, std::ptr::null_mut(), 0) == 0 && value > 0 {
            return Some(value as u64);
        }
    }
    None
}

/// The line `app.log` gets about the limit when the front starts.
pub fn open_files_said(raised: Result<(u64, u64), String>) -> String {
    match raised {
        Ok((before, after)) if after > before => format!("open files: limit raised from {before} to {after}"),
        Ok((_, after)) => format!("open files: limit {after}"),
        Err(e) => format!("open files: the limit could not be raised ({e})"),
    }
}

fn bind_records(socket: &Path) -> std::io::Result<UnixListener> {
    if let Some(dir) = socket.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // A socket a shell before this one left behind.
    let _ = std::fs::remove_file(socket);
    let listener = UnixListener::bind(socket)?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

fn answer_one(records: &Records, stream: UnixStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
    let mut line = String::new();
    let mut reader = BufReader::new(&stream);
    if reader.read_line(&mut line).is_err() {
        return;
    }
    let mut writer = &stream;
    let _ = writer.write_all(answer(records, &line).as_bytes());
}

async fn accept(front: Arc<Front>, listener: tokio::net::TcpListener) {
    let mut backoff = ACCEPT_BACKOFF_LEAST;
    loop {
        let client = match listener.accept().await {
            Ok((client, _)) => {
                backoff = ACCEPT_BACKOFF_LEAST;
                client
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => {
                // Out of file descriptors, or the system out of something: said, and not spun on.
                front.notes.note("accept failed", &e.to_string());
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(ACCEPT_BACKOFF_MOST);
                continue;
            }
        };
        if front.open.load(Ordering::SeqCst) >= front.most.load(Ordering::SeqCst) {
            front.notes.note("busy (too many open)", "");
            /* A task of its own: answering waits a moment for the request to be read. */
            tokio::spawn(refuse(client, 503, BUSY));
            continue;
        }
        let passing = front.clone();
        passed(&front, async move { pass_on(&passing, client).await });
    }
}

/// One connection's place in `open`, given back when it is dropped: when its work returns, and when it panics (a task
/// that panics is dropped, and what it held with it). A count given back by a statement after the work was skipped by a panic, and every
/// panic then held a place for good, until `open` reached `MOST` and every caller was told Kehikot is busy.
struct Slot(Arc<Front>);

impl Slot {
    fn take(front: &Arc<Front>) -> Slot {
        front.open.fetch_add(1, Ordering::SeqCst);
        Slot(front.clone())
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.open.fetch_sub(1, Ordering::SeqCst);
    }
}

/// `work` for one connection, as a task on the front's runtime, holding a slot in `open` for as long as it runs, whatever
/// way it ends.
fn passed(front: &Arc<Front>, work: impl std::future::Future<Output = ()> + Send + 'static) {
    let slot = Slot::take(front);
    front.io.spawn(async move {
        let _slot = slot;
        work.await;
    });
}

/// What a caller is told when the front cannot take its connection now.
const BUSY: &str = "Kehikot is busy: too many connections are open. Nothing was done; try again in a moment.";

/// Connect to the host at `port`, at most 500 ms.
async fn dial(port: u16) -> Option<tokio::net::TcpStream> {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    tokio::time::timeout(Duration::from_millis(500), tokio::net::TcpStream::connect(addr)).await.ok()?.ok()
}

/// Reach the host for one connection: at once when it answers and has room in its accept queue, else held up to
/// `hold`. None when neither came.
async fn reach(front: &Arc<Front>, hold: Duration) -> Option<tokio::net::TcpStream> {
    let until = Instant::now() + hold;
    loop {
        if front.backend() != 0 {
            let place = tokio::time::timeout(until.saturating_duration_since(Instant::now()), front.queue.places.acquire()).await.ok()?.ok()?;
            // Read once the place is had: the host may have gone, or another come, while waiting for it.
            let port = front.backend();
            if let Some(up) = if port == 0 { None } else { dial(port).await } {
                place.forget();
                if front.queue.add() {
                    tokio::spawn(prove(front.clone()));
                }
                return Some(up);
            }
        }
        if Instant::now() >= until {
            return None;
        }
        tokio::time::sleep(RETRY).await;
    }
}

/// Ask the host for its health behind the connections that wait, and give their places back when it answers: it took
/// them first. Again while enough wait; a host that is gone is tried until another is up (`Queue::fresh`).
async fn prove(front: Arc<Front>) {
    while let Some((host, n)) = front.queue.due() {
        let port = front.backend();
        if port != 0 && tokio::time::timeout(HOLD, answers(port, front.public)).await.unwrap_or(false) {
            front.queue.taken(host, n);
        } else {
            tokio::time::sleep(RETRY).await;
        }
    }
}

/// Whether the host at `port` answers a request with anything at all.
async fn answers(port: u16, public: u16) -> bool {
    let Some(mut asked) = dial(port).await else { return false };
    let request = format!("GET /host/health HTTP/1.0\r\nHost: 127.0.0.1:{public}\r\nConnection: close\r\n\r\n");
    let mut first = [0u8; 1];
    asked.write_all(request.as_bytes()).await.is_ok() && matches!(asked.read(&mut first).await, Ok(n) if n > 0)
}

async fn pass_on(front: &Arc<Front>, mut client: tokio::net::TcpStream) {
    let Ok(caller) = client.peer_addr().map(|a| a.port()) else {
        front.notes.note("caller gone before it was passed on", "");
        return;
    };
    let Some(mut up) = reach(front, HOLD).await else {
        front.notes.note(if front.backend() == 0 { "held 30 s, no host (restarting)" } else { "held 30 s, the host did not take it" }, "");
        // Nothing came: the caller is told so, in HTTP, with when to try again —
        // never a bare close, which a client reads as a reset (#795).
        refuse(client, 503, "Kehikot is restarting and did not come back within 30 seconds. Nothing was done; try again in a moment.").await;
        return;
    };
    let Ok(ours) = up.local_addr().map(|a| a.port()) else {
        front.notes.note("no address towards the host", "");
        refuse(client, 503, BUSY).await;
        return;
    };
    // Before the first byte: the host may ask for it as soon as it reads one.
    front.records.put(ours, caller);
    let _ = client.set_nodelay(true);
    let _ = up.set_nodelay(true);
    // Bytes both ways until both are done; a direction that ends closes the other's writing side, so a half-close is
    // passed on as one.
    let _ = tokio::io::copy_bidirectional(&mut client, &mut up).await;
    front.records.take(ours);
}

/// Answer a connection the front cannot pass on with an HTTP status and words,
/// `Retry-After` and `Connection: close`. What the caller sent is read first
/// (up to a moment, and 64 KB): a socket closed with unread bytes in it is
/// RESET, and the caller would see `ECONNRESET` instead of the words. The body
/// is JSON with `error`, which an MCP client shows. Pure HTTP/1.1, no client
/// state: a caller that sent nothing still gets it.
pub async fn refuse(mut client: tokio::net::TcpStream, status: u16, why: &'static str) {
    let mut sink = [0u8; 8192];
    let mut read = 0usize;
    while read < 64 * 1024 {
        match tokio::time::timeout(Duration::from_millis(200), client.read(&mut sink)).await {
            Ok(Ok(0)) | Ok(Err(_)) | Err(_) => break,
            Ok(Ok(n)) => read += n,
        }
    }
    let body = format!("{{\"ok\":false,\"error\":{}}}", json_text(why));
    let head = format!(
        "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nRetry-After: {RETRY_AFTER_S}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        if status == 503 { "Service Unavailable" } else { "Error" },
        body.len()
    );
    let _ = client.write_all(head.as_bytes()).await;
    let _ = client.write_all(body.as_bytes()).await;
    let _ = client.shutdown().await;
    // Read whatever else comes until the caller closes, so the close is a FIN on both sides.
    while let Ok(Ok(n)) = tokio::time::timeout(Duration::from_millis(500), client.read(&mut sink)).await {
        if n == 0 {
            break;
        }
    }
}

/// A JSON string literal, for the one line `refuse` says.
fn json_text(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A loopback port nobody holds now, for the host to listen on.
pub fn spare_port() -> std::io::Result<u16> {
    let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))?;
    Ok(listener.local_addr()?.port())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpStream;

    /// Held by the tests that open thousands of connections, so no two of them share the machine's ephemeral ports
    /// (`AddrNotAvailable`) or starve the tests beside them.
    static HEAVY: Mutex<()> = Mutex::new(());

    fn heavy() -> std::sync::MutexGuard<'static, ()> {
        HEAVY.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether the tests that open thousands of connections run: only where `KEHIKKO_LOAD_TESTS` is set (CI's `rust`
    /// job). On a person's Mac they once ran out of local ports for every program (2026-12-16 10:50: 29201 connections
    /// in TIME_WAIT, three runs back to back), so a plain `cargo test` skips them and says so.
    fn load_tests(name: &str) -> bool {
        let on = std::env::var("KEHIKKO_LOAD_TESTS").is_ok();
        if !on {
            eprintln!("{name}: skipped, a load test (set KEHIKKO_LOAD_TESTS=1 to run it; CI does)");
        }
        on
    }

    /// Closed with a reset, not a FIN: the test's own end of a connection leaves no TIME_WAIT holding a local port.
    fn reset_on_close(c: &TcpStream) {
        use std::os::fd::AsRawFd;
        let linger = libc::linger { l_onoff: 1, l_linger: 0 };
        unsafe {
            libc::setsockopt(c.as_raw_fd(), libc::SOL_SOCKET, libc::SO_LINGER, &linger as *const _ as *const libc::c_void, std::mem::size_of::<libc::linger>() as libc::socklen_t);
        }
    }

    /// Runs the test named `name` alone in a child process of this test binary, with `flag` set there, and fails with
    /// what it said when it fails. The child is where the test's own work runs; the parent only waits.
    fn in_a_child(name: &str, flag: &str) {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture", "--test-threads", "1"])
            .env(flag, "1")
            .output()
            .unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success() && said.contains("1 passed"), "{said}");
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("kehikko-front-{}-{name}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        dir.join("front.sock")
    }

    /// A stand-in host: answers each connection with the bytes it got, and
    /// says on `told` the caller port the front's record had for it at the
    /// moment the first byte arrived.
    fn host(front: Arc<Front>) -> (u16, std::sync::mpsc::Receiver<Option<u16>>) {
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let peer = stream.peer_addr().unwrap().port();
                let mut s = stream;
                let mut buf = [0u8; 64];
                let n = s.read(&mut buf).unwrap_or(0);
                let _ = tx.send(front.records.get(peer));
                let _ = s.write_all(&buf[..n]);
            }
        });
        (port, rx)
    }

    /// A stand-in host for the load tests: echoes what each connection sends, every connection a task on ONE thread, so
    /// the test process gains no thread per connection (a thread each ran a CI runner out of threads at 2000).
    fn echo_host() -> u16 {
        let host = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).unwrap();
        let port = host.local_addr().unwrap().port();
        host.set_nonblocking(true).unwrap();
        std::thread::spawn(move || {
            let io = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            io.block_on(async move {
                let host = tokio::net::TcpListener::from_std(host).unwrap();
                loop {
                    let Ok((mut s, _)) = host.accept().await else { continue };
                    tokio::spawn(async move {
                        let mut buf = [0u8; 64];
                        while let Ok(n) = s.read(&mut buf).await {
                            if n == 0 || s.write_all(&buf[..n]).await.is_err() {
                                break;
                            }
                        }
                    });
                }
            });
        });
        port
    }

    #[test]
    fn passes_bytes_on_and_keeps_the_record_only_while_open() {
        let public = spare_port().unwrap();
        let front = Front::open(public, &scratch("bytes")).unwrap();
        let (inner, told) = host(front.clone());
        front.up(inner);
        let mut c = TcpStream::connect(("127.0.0.1", public)).unwrap();
        let caller = c.local_addr().unwrap().port();
        c.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
        let mut back = [0u8; 18];
        c.read_exact(&mut back).unwrap();
        assert_eq!(&back, b"GET / HTTP/1.1\r\n\r\n");
        // Written before the first byte reached the host.
        assert_eq!(told.recv().unwrap(), Some(caller));
        drop(c);
        let until = Instant::now() + Duration::from_secs(3);
        while front.records.len() > 0 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(front.records.len(), 0);
    }

    #[test]
    fn holds_a_connection_while_no_host_answers_and_passes_it_on_when_one_does() {
        let public = spare_port().unwrap();
        let front = Front::open(public, &scratch("hold")).unwrap();
        let (inner, _told) = host(front.clone());
        let mut c = TcpStream::connect(("127.0.0.1", public)).unwrap();
        c.write_all(b"ping").unwrap();
        std::thread::sleep(Duration::from_millis(400));
        front.up(inner);
        let mut back = [0u8; 4];
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        c.read_exact(&mut back).unwrap();
        assert_eq!(&back, b"ping");
    }

    /// #795: past the cap a connection was dropped, which the caller read as ECONNRESET for a call the host would have
    /// answered. Now it is told, in HTTP, that Kehikot is busy and when to try again; and below the cap all pass.
    #[test]
    fn past_the_cap_a_caller_is_told_busy_never_reset() {
        let public = spare_port().unwrap();
        let front = Front::open(public, &scratch("cap")).unwrap();
        let (inner, _told) = host(front.clone());
        front.up(inner);
        front.set_most(2);
        // Two held open: the cap is reached.
        let mut held = Vec::new();
        for _ in 0..2 {
            let mut c = TcpStream::connect(("127.0.0.1", public)).unwrap();
            c.write_all(b"x").unwrap();
            let mut b = [0u8; 1];
            c.read_exact(&mut b).unwrap();
            held.push(c);
        }
        let mut third = TcpStream::connect(("127.0.0.1", public)).unwrap();
        third.write_all(b"POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 2\r\n\r\n{}").unwrap();
        third.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut said = String::new();
        third.read_to_string(&mut said).unwrap();
        assert!(said.starts_with("HTTP/1.1 503 "), "{said}");
        assert!(said.contains("Retry-After: 5"));
        assert!(said.contains("Kehikot is busy"));
        drop(held);
    }

    #[test]
    fn a_refusal_is_read_whole_by_a_caller_that_sent_a_body() {
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (c, _) = listener.accept().unwrap();
            let io = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            io.block_on(async move {
                c.set_nonblocking(true).unwrap();
                let c = tokio::net::TcpStream::from_std(c).unwrap();
                refuse(c, 503, "Kehikot is restarting and did not come back within 30 seconds. Nothing was done; try again in a moment.").await;
            });
        });
        let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
        c.write_all(&vec![b'a'; 20_000]).unwrap();
        let mut said = String::new();
        c.read_to_string(&mut said).unwrap();
        assert!(said.contains("\"error\":\"Kehikot is restarting"), "{said}");
    }

    /// What could not be passed on is said: at once the first time, then at most every `SAY_EVERY` with the counts,
    /// so a storm of thousands is one line.
    #[test]
    fn what_is_not_passed_on_is_said_counted_and_not_flooded() {
        let said = Arc::new(Mutex::new(Vec::<String>::new()));
        let into = said.clone();
        let notes = Notes::new(move |line| into.lock().unwrap().push(line.to_string()));
        notes.note("accept failed", "Too many open files (os error 24)");
        for _ in 0..999 {
            notes.note("accept failed", "Too many open files (os error 24)");
            notes.note("busy (too many open)", "");
        }
        assert_eq!(said.lock().unwrap().len(), 1, "one line at once, the rest held: {:?}", said.lock().unwrap());
        notes.flush();
        let lines = said.lock().unwrap().clone();
        assert_eq!(lines[0], "not passed on to the host: 1 accept failed (Too many open files (os error 24))");
        assert_eq!(lines[1], "not passed on to the host: 999 accept failed (Too many open files (os error 24)); 999 busy (too many open)");
        notes.flush();
        assert_eq!(said.lock().unwrap().len(), 2, "nothing new, nothing said");
    }

    /// A busy caller is said in the log too, not only told.
    #[test]
    fn a_busy_refusal_is_said() {
        let public = spare_port().unwrap();
        let said = Arc::new(Mutex::new(Vec::<String>::new()));
        let into = said.clone();
        let front = Front::open_saying(public, &scratch("busy-said"), move |line| into.lock().unwrap().push(line.to_string())).unwrap();
        let (inner, _told) = host(front.clone());
        front.up(inner);
        front.set_most(0);
        let mut c = TcpStream::connect(("127.0.0.1", public)).unwrap();
        c.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
        let mut back = String::new();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        c.read_to_string(&mut back).unwrap();
        assert!(back.starts_with("HTTP/1.1 503 "), "{back}");
        front.notes.flush();
        assert!(said.lock().unwrap().iter().any(|line| line.contains("busy (too many open)")), "{:?}", said.lock().unwrap());
    }

    /// Load: about 2000 connections held open through the front, then a reconnect storm of 2000 more from many
    /// threads at once. Every caller gets its bytes back or is told in HTTP to try again — never an empty reply or a
    /// reset, whatever runs out (threads: two per connection here, three with the stand-in host; file descriptors).
    #[test]
    fn two_thousand_held_and_a_storm_never_reset() {
        if !load_tests("two_thousand_held_and_a_storm_never_reset") {
            return;
        }
        let _heavy = heavy();
        raise_file_limit();
        let public = spare_port().unwrap();
        let said = Arc::new(Mutex::new(Vec::<String>::new()));
        let into = said.clone();
        let front = Front::open_saying(public, &scratch("load"), move |line| into.lock().unwrap().push(line.to_string())).unwrap();
        let inner = echo_host();
        front.up(inner);
        let outcome = |c: &mut TcpStream| -> &'static str {
            c.set_read_timeout(Some(Duration::from_secs(40))).unwrap();
            if c.write_all(b"x").is_err() {
                return "reset";
            }
            let mut b = [0u8; 12];
            match c.read(&mut b) {
                Ok(1) if b[0] == b'x' => "passed",
                Ok(n) if n > 0 && b[..n].starts_with(b"HTTP/1.1 503") => "busy",
                Ok(0) => "empty",
                Ok(_) => "other",
                Err(_) => "reset",
            }
        };
        let mut held = Vec::new();
        let mut counts: HashMap<&'static str, usize> = HashMap::new();
        for _ in 0..2000 {
            match TcpStream::connect(("127.0.0.1", public)) {
                Ok(mut c) => {
                    reset_on_close(&c);
                    *counts.entry(outcome(&mut c)).or_default() += 1;
                    held.push(c);
                }
                Err(_) => *counts.entry("refused").or_default() += 1,
            }
        }
        let storm: Vec<_> = (0..50)
            .map(|_| {
                std::thread::spawn(move || {
                    let mut seen: HashMap<&'static str, usize> = HashMap::new();
                    for _ in 0..40 {
                        let one = match TcpStream::connect(("127.0.0.1", public)) {
                            Ok(mut c) => {
                                reset_on_close(&c);
                                c.set_read_timeout(Some(Duration::from_secs(40))).unwrap();
                                if c.write_all(b"y").is_err() {
                                    "reset"
                                } else {
                                    let mut b = [0u8; 12];
                                    match c.read(&mut b) {
                                        Ok(1) if b[0] == b'y' => "passed",
                                        Ok(n) if n > 0 && b[..n].starts_with(b"HTTP/1.1 503") => "busy",
                                        Ok(0) => "empty",
                                        Ok(_) => "other",
                                        Err(_) => "reset",
                                    }
                                }
                            }
                            Err(_) => "refused",
                        };
                        *seen.entry(one).or_default() += 1;
                    }
                    seen
                })
            })
            .collect();
        for one in storm {
            for (k, n) in one.join().unwrap() {
                *counts.entry(k).or_default() += n;
            }
        }
        drop(held);
        front.notes.flush();
        let bad: usize = ["empty", "reset", "other"].iter().map(|k| counts.get(k).copied().unwrap_or(0)).sum();
        assert_eq!(bad, 0, "every caller answered or told: {counts:?}; said: {:?}", said.lock().unwrap());
        assert!(counts.get("passed").copied().unwrap_or(0) >= 2000, "{counts:?}");
    }

    /// The front's threads do not grow with what it holds: 2000 connections held open through it, and a reconnect storm
    /// of 1000 more, add no thread to the process. The stand-in host here is a task on one thread too, so every thread
    /// the process gains would be the front's. Before, the front made two threads per connection (#3088: 1178 threads
    /// for about 1150 connections).
    #[test]
    fn threads_do_not_grow_with_connections() {
        const CHILD: &str = "KEHIKKO_FRONT_THREADS_CHILD";
        if std::env::var(CHILD).is_err() {
            if !load_tests("threads_do_not_grow_with_connections") {
                return;
            }
            let _heavy = heavy();
            return in_a_child("front::tests::threads_do_not_grow_with_connections", CHILD);
        }
        raise_file_limit();
        let host_port = echo_host();
        let public = spare_port().unwrap();
        let front = Front::open_saying(public, &scratch("threads").join("records.sock"), |_| {}).unwrap();
        front.up(host_port);
        // Settled: the runtime's threads are up once something ran on it.
        let mut warm = TcpStream::connect(("127.0.0.1", public)).unwrap();
        warm.write_all(b"w").unwrap();
        let mut b = [0u8; 1];
        warm.read_exact(&mut b).unwrap();
        let before = threads();
        let mut held = Vec::new();
        for _ in 0..2000 {
            let mut c = TcpStream::connect(("127.0.0.1", public)).unwrap();
            reset_on_close(&c);
            c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            c.write_all(b"x").unwrap();
            c.read_exact(&mut b).unwrap();
            assert_eq!(&b, b"x");
            held.push(c);
        }
        let holding = threads();
        // The storm: 1000 more from 20 threads at once, each passed on and closed.
        let storm: Vec<_> = (0..20)
            .map(|_| {
                std::thread::spawn(move || {
                    for _ in 0..50 {
                        let mut c = TcpStream::connect(("127.0.0.1", public)).unwrap();
                        reset_on_close(&c);
                        c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
                        c.write_all(b"y").unwrap();
                        let mut b = [0u8; 1];
                        c.read_exact(&mut b).unwrap();
                        assert_eq!(&b, b"y");
                    }
                })
            })
            .collect();
        let during = threads();
        for one in storm {
            one.join().unwrap();
        }
        let until = Instant::now() + Duration::from_secs(10);
        while front.open.load(Ordering::SeqCst) != 2001 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(front.open.load(Ordering::SeqCst), 2001, "the storm's connections are given back, the held ones kept");
        // 20 storm threads of the test's own at most; the front adds none.
        assert!(holding <= before + 2, "2000 held: {before} threads before, {holding} holding");
        assert!(during <= before + 20 + 2, "the storm: {before} before, {during} during");
        drop(held);
    }

    /// This process's threads, as the kernel counts them (no process spawned: the load tests beside it hold most of
    /// the file descriptors a `ps` would need).
    fn threads() -> usize {
        unsafe {
            let mut info: libc::proc_taskinfo = std::mem::zeroed();
            let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
            let got = libc::proc_pidinfo(std::process::id() as libc::c_int, libc::PROC_PIDTASKINFO, 0, &mut info as *mut _ as *mut libc::c_void, size);
            assert_eq!(got, size, "proc_pidinfo");
            info.pti_threadnum as usize
        }
    }

    /// The test process holds every end itself (caller, front, stand-in host): it needs more than the default.
    fn raise_file_limit() {
        unsafe {
            let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) == 0 {
                limit.rlim_cur = limit.rlim_max.min(32_768);
                let _ = libc::setrlimit(libc::RLIMIT_NOFILE, &limit);
            }
        }
    }

    /// A front started under a soft limit of 128 open files passes 300 connections at once on, refusing none: it raises
    /// its own limit when it starts. In a child process of the test binary, so the low limit is never this one's.
    #[test]
    fn a_low_open_files_limit_refuses_no_caller() {
        const CHILD: &str = "KEHIKKO_FRONT_LOW_LIMIT_CHILD";
        if std::env::var(CHILD).is_err() {
            if !load_tests("a_low_open_files_limit_refuses_no_caller") {
                return;
            }
            let _heavy = heavy();
            return in_a_child("front::tests::a_low_open_files_limit_refuses_no_caller", CHILD);
        }
        unsafe {
            let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit);
            limit.rlim_cur = 128;
            assert_eq!(libc::setrlimit(libc::RLIMIT_NOFILE, &limit), 0);
        }
        let raised = raise_open_files();
        let (_, after) = raised.clone().unwrap();
        assert!(after >= 2048, "{}", open_files_said(raised));
        // A stand-in host that answers each connection with one byte and holds it open.
        let host = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).unwrap();
        let host_port = host.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in host.incoming().flatten() {
                std::thread::spawn(move || {
                    let mut stream = stream;
                    let _ = stream.write_all(b"!");
                    let mut sink = [0u8; 64];
                    while matches!(stream.read(&mut sink), Ok(n) if n > 0) {}
                });
            }
        });
        let said = Arc::new(Mutex::new(Vec::<String>::new()));
        let heard = said.clone();
        let public = spare_port().unwrap();
        let front = Front::open_saying(public, &scratch("low-limit").join("records.sock"), move |line| heard.lock().unwrap().push(line.to_string())).unwrap();
        front.up(host_port);
        let mut held = Vec::new();
        for _ in 0..300 {
            let mut c = TcpStream::connect(("127.0.0.1", public)).unwrap();
            reset_on_close(&c);
            c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            let mut one = [0u8; 1];
            c.read_exact(&mut one).unwrap();
            assert_eq!(&one, b"!", "passed on to the host");
            held.push(c);
        }
        front.notes.flush();
        assert!(said.lock().unwrap().is_empty(), "nothing refused: {:?}", said.lock().unwrap());
    }

    /// A pass thread that panics gives its slot back: `open` is 0 again once they are gone, and the front still takes
    /// connections. Before, the count was given back by a line after the work, which a panic skipped.
    #[test]
    fn a_pass_that_panics_gives_its_slot_back() {
        let front = Front::open_saying(spare_port().unwrap(), &scratch("panics").join("records.sock"), |_| {}).unwrap();
        front.set_most(16);
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let (done, finished) = std::sync::mpsc::channel();
        for _ in 0..64 {
            let done = done.clone();
            passed(&front, async move {
                let _said = Said(done);
                panic!("a pass that panics");
            });
        }
        for _ in 0..64 {
            finished.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        let until = Instant::now() + Duration::from_secs(5);
        while front.open.load(Ordering::SeqCst) != 0 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::panic::set_hook(hook);
        assert_eq!(front.open.load(Ordering::SeqCst), 0, "64 panics, most 16: every slot given back");
    }

    /// Says it is done when dropped, which a panic does as it unwinds.
    struct Said(std::sync::mpsc::Sender<()>);
    impl Drop for Said {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }

    #[test]
    fn a_hold_that_runs_out_gives_up() {
        let front = Front::open_saying(spare_port().unwrap(), &scratch("hold-out"), |_| {}).unwrap();
        assert!(front.io.block_on(reach(&front, Duration::from_millis(250))).is_none());
    }

    #[test]
    fn answers_a_record_or_none() {
        let records = Records::default();
        records.put(53001, 52001);
        assert_eq!(answer(&records, "53001\n"), "52001\n");
        assert_eq!(answer(&records, "53002\n"), "-\n");
        assert_eq!(answer(&records, "not a port\n"), "-\n");
        records.take(53001);
        assert_eq!(answer(&records, "53001\n"), "-\n");
    }

    /// The real host behind the front, end to end, on spare ports and scratch
    /// folders: `KEHIKKO_E2E_HOST=<a kehikko checkout> cargo test --lib front::tests::e2e -- --ignored`.
    /// The host restarts under a held connection, and its own MCP door, SSE and
    /// the caller record work through the front.
    #[test]
    #[ignore]
    fn e2e() {
        use std::process::{Command, Stdio};
        let checkout = std::env::var("KEHIKKO_E2E_HOST").expect("KEHIKKO_E2E_HOST names a kehikko checkout");
        let scratch = std::env::temp_dir().join(format!("kehikko-front-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&scratch);
        std::fs::create_dir_all(&scratch).unwrap();
        let socket = scratch.join("front.sock");
        let public = spare_port().unwrap();
        let front = Front::open(public, &socket).unwrap();
        let start = |listen: u16| {
            // HOME is the scratch folder, so every machine-level place the host keeps is under it; the lists it
            // would fetch are off, and PATH has no `gh`: nothing reaches GitHub, the person's data or their app.
            let bun = std::env::var("KEHIKKO_E2E_BUN").unwrap_or_else(|_| "bun".into());
            let mut cmd = Command::new(bun);
            cmd.current_dir(&checkout)
                .args(["run", "server/server.ts"])
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env("PORT", public.to_string())
                .env("KEHIKKO_LISTEN_PORT", listen.to_string())
                .env("KEHIKKO_FRONT_RECORDS", &socket)
                .env("HOME", scratch.join("home"))
                .env("CLAUDE_CONFIG", scratch.join("claude"))
                .env("KEHIKOT_LOGS_DIR", scratch.join("logs"))
                .env("KEHIKOT_OFFICIAL_LIST", "off")
                .env("KEHIKOT_UPDATE_FEED", "off")
                .env("KEHIKOT_APP_PROTOCOLS", "off")
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            let child = cmd.spawn().unwrap();
            let until = Instant::now() + Duration::from_secs(60);
            while !crate::host::healthy_at(listen, public) {
                assert!(Instant::now() < until, "the host did not come up on {listen}");
                std::thread::sleep(Duration::from_millis(200));
            }
            front.up(listen);
            child
        };
        let ask = move |text: String| {
            let mut c = TcpStream::connect(("127.0.0.1", public)).unwrap();
            c.set_read_timeout(Some(Duration::from_secs(40))).unwrap();
            c.write_all(text.as_bytes()).unwrap();
            let mut said = String::new();
            let _ = c.read_to_string(&mut said);
            said
        };
        let health = move || ask(format!("GET /host/health HTTP/1.0\r\nHost: 127.0.0.1:{public}\r\n\r\n"));
        let mut host = start(spare_port().unwrap());
        assert!(health().starts_with("HTTP/1.1 200"), "health through the front");
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"e2e","version":"0"}}}"#;
        let mcp = ask(format!(
            "POST /mcp HTTP/1.0\r\nHost: 127.0.0.1:{public}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ));
        assert!(mcp.contains("\"protocolVersion\""), "the host's own MCP door through the front: {mcp}");
        // A page-only write from no page is refused, through the front as without it.
        let refused = ask(format!("POST /host/inbox/act HTTP/1.0\r\nHost: 127.0.0.1:{public}\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{{}}"));
        assert!(refused.starts_with("HTTP/1.1 403"), "page-only refused: {refused}");

        // The host restarts: a request made while it is down is held, and answered by the new one.
        front.down();
        let _ = host.kill();
        let _ = host.wait();
        let held = std::thread::spawn(health);
        std::thread::sleep(Duration::from_secs(2));
        host = start(spare_port().unwrap());
        let answered = held.join().unwrap();
        assert!(answered.starts_with("HTTP/1.1 200"), "held through the restart: {answered}");
        let _ = host.kill();
        let _ = host.wait();
        let _ = std::fs::remove_dir_all(&scratch);
    }

    /// A host whose event loop is held while every agent session reconnects at once (host issue 801): no more
    /// connections may wait in its accept queue than the queue holds, and every caller is answered.
    #[test]
    fn a_burst_waits_in_the_front_not_in_the_hosts_accept_queue() {
        const CALLERS: usize = 400;
        let public = spare_port().unwrap();
        let front = Front::open_saying(public, &scratch("burst"), |_| {}).unwrap();
        let host = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        // As long a queue as the system gives, so what piles up is seen where it would not be reset (Linux).
        unsafe {
            use std::os::fd::AsRawFd;
            libc::listen(host.as_raw_fd(), 4096);
        }
        front.up(host.local_addr().unwrap().port());
        let callers: Vec<_> = (0..CALLERS)
            .map(|_| {
                std::thread::spawn(move || {
                    let mut c = TcpStream::connect(("127.0.0.1", public)).ok()?;
                    c.set_read_timeout(Some(Duration::from_secs(20))).ok()?;
                    c.write_all(b"GET / HTTP/1.1\r\n\r\n").ok()?;
                    let mut said = String::new();
                    c.read_to_string(&mut said).ok()?;
                    said.starts_with("HTTP/1.1 200").then_some(())
                })
            })
            .collect();
        host.set_nonblocking(true).unwrap();
        let mut most = 0;
        let until = Instant::now() + Duration::from_secs(20);
        while callers.iter().any(|c| !c.is_finished()) && Instant::now() < until {
            // The loop is held, then everything that waits is taken at once, as Bun does.
            std::thread::sleep(Duration::from_millis(300));
            let mut taken = Vec::new();
            while let Ok((c, _)) = host.accept() {
                taken.push(c);
            }
            most = most.max(taken.len());
            for mut c in taken {
                c.set_nonblocking(false).unwrap();
                let _ = c.set_read_timeout(Some(Duration::from_secs(2)));
                let mut asked = [0u8; 1024];
                let _ = c.read(&mut asked);
                let _ = c.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nok");
            }
        }
        let answered = callers.into_iter().filter_map(|c| c.join().unwrap()).count();
        assert_eq!((answered, most <= 128), (CALLERS, true), "answered, and at most 128 waited at once ({most})");
    }

    #[test]
    fn the_records_socket_answers_one_line() {
        let public = spare_port().unwrap();
        let socket = scratch("socket");
        let front = Front::open(public, &socket).unwrap();
        front.records.put(53001, 52001);
        let mut s = UnixStream::connect(&socket).unwrap();
        s.write_all(b"53001\n").unwrap();
        let mut said = String::new();
        s.read_to_string(&mut said).unwrap();
        assert_eq!(said, "52001\n");
    }
}
