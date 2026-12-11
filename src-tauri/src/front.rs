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

use std::collections::HashMap;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::atomic::{AtomicU16, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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

/// How long a caller told Kehikot is restarting or busy is asked to wait, in seconds.
pub const RETRY_AFTER_S: u64 = 5;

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

/// The public port, held.
pub struct Front {
    /// Where the host listens now; 0 while none does.
    backend: AtomicU16,
    pub records: Records,
    open: AtomicUsize,
    /// `MOST`, or fewer in a test.
    most: AtomicUsize,
}

impl Front {
    /// Hold `port` on both loopback addresses and answer the records at
    /// `socket`. Both addresses or neither: a frame's `*.localhost` address
    /// reaches `::1` first on macOS, and a front on one of them would leave the
    /// other to whatever else takes it.
    pub fn open(port: u16, socket: &Path) -> std::io::Result<Arc<Front>> {
        let v4 = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))?;
        let v6 = TcpListener::bind(SocketAddr::from((Ipv6Addr::LOCALHOST, port)))?;
        let records = bind_records(socket)?;
        let front = Arc::new(Front {
            backend: AtomicU16::new(0),
            records: Records::default(),
            open: AtomicUsize::new(0),
            most: AtomicUsize::new(MOST),
        });
        for listener in [v4, v6] {
            let front = front.clone();
            std::thread::spawn(move || accept(front, listener));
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

fn accept(front: Arc<Front>, listener: TcpListener) {
    for client in listener.incoming() {
        let Ok(client) = client else { continue };
        if front.open.load(Ordering::SeqCst) >= front.most.load(Ordering::SeqCst) {
            /* On a thread of its own: answering waits a moment for the request to be read. */
            std::thread::spawn(move || refuse(client, 503, "Kehikot is busy: too many connections are open. Nothing was done; try again in a moment."));
            continue;
        }
        front.open.fetch_add(1, Ordering::SeqCst);
        let front = front.clone();
        std::thread::spawn(move || {
            pass_on(&front, client);
            front.open.fetch_sub(1, Ordering::SeqCst);
        });
    }
}

/// Reach the host for one connection: at once when it answers, else held up to
/// `hold` while none does. None when it did not come.
pub fn reach(backend: impl Fn() -> u16, hold: Duration) -> Option<TcpStream> {
    let until = Instant::now() + hold;
    loop {
        let port = backend();
        if port != 0 {
            let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
            if let Ok(up) = TcpStream::connect_timeout(&addr, Duration::from_millis(500)) {
                return Some(up);
            }
        }
        if Instant::now() >= until {
            return None;
        }
        std::thread::sleep(RETRY);
    }
}

fn pass_on(front: &Front, client: TcpStream) {
    let Ok(caller) = client.peer_addr().map(|a| a.port()) else { return };
    let Some(up) = reach(|| front.backend(), HOLD) else {
        // Nothing came: the caller is told so, in HTTP, with when to try again —
        // never a bare close, which a client reads as a reset (#795).
        refuse(client, 503, "Kehikot is restarting and did not come back within 30 seconds. Nothing was done; try again in a moment.");
        return;
    };
    let Ok(ours) = up.local_addr().map(|a| a.port()) else { return };
    // Before the first byte: the host may ask for it as soon as it reads one.
    front.records.put(ours, caller);
    let _ = client.set_nodelay(true);
    let _ = up.set_nodelay(true);
    pipe(client, up);
    front.records.take(ours);
}

/// Answer a connection the front cannot pass on with an HTTP status and words,
/// `Retry-After` and `Connection: close`. What the caller sent is read first
/// (up to a moment, and 64 KB): a socket closed with unread bytes in it is
/// RESET, and the caller would see `ECONNRESET` instead of the words. The body
/// is JSON with `error`, which an MCP client shows. Pure HTTP/1.1, no client
/// state: a caller that sent nothing still gets it.
pub fn refuse(mut client: TcpStream, status: u16, why: &str) {
    let _ = client.set_read_timeout(Some(Duration::from_millis(200)));
    let mut sink = [0u8; 8192];
    let mut read = 0usize;
    while read < 64 * 1024 {
        match client.read(&mut sink) {
            Ok(0) => break,
            Ok(n) => read += n,
            Err(_) => break,
        }
    }
    let body = format!("{{\"ok\":false,\"error\":{}}}", json_text(why));
    let head = format!(
        "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nRetry-After: {RETRY_AFTER_S}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        if status == 503 { "Service Unavailable" } else { "Error" },
        body.len()
    );
    let _ = client.write_all(head.as_bytes());
    let _ = client.write_all(body.as_bytes());
    let _ = client.shutdown(Shutdown::Write);
    // Read whatever else comes until the caller closes, so the close is a FIN on both sides.
    let _ = client.set_read_timeout(Some(Duration::from_millis(500)));
    while matches!(client.read(&mut sink), Ok(n) if n > 0) {}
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

/// Bytes both ways until both are done. Each direction that ends closes the
/// other's writing side, so a half-close is passed on as one.
pub fn pipe(a: TcpStream, b: TcpStream) {
    let (Ok(a2), Ok(b2)) = (a.try_clone(), b.try_clone()) else { return };
    let there = std::thread::spawn(move || copy(a, b2));
    copy(b, a2);
    let _ = there.join();
}

fn copy(mut from: TcpStream, mut to: TcpStream) {
    let mut buf = [0u8; 16 * 1024];
    loop {
        match from.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if to.write_all(&buf[..n]).is_err() {
                    break;
                }
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    let _ = to.shutdown(Shutdown::Write);
    let _ = from.shutdown(Shutdown::Read);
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
            refuse(c, 503, "Kehikot is restarting and did not come back within 30 seconds. Nothing was done; try again in a moment.");
        });
        let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
        c.write_all(&vec![b'a'; 20_000]).unwrap();
        let mut said = String::new();
        c.read_to_string(&mut said).unwrap();
        assert!(said.contains("\"error\":\"Kehikot is restarting"), "{said}");
    }

    #[test]
    fn a_hold_that_runs_out_gives_up() {
        assert!(reach(|| 0, Duration::from_millis(250)).is_none());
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
        let held = std::thread::spawn(move || health());
        std::thread::sleep(Duration::from_secs(2));
        host = start(spare_port().unwrap());
        let answered = held.join().unwrap();
        assert!(answered.starts_with("HTTP/1.1 200"), "held through the restart: {answered}");
        let _ = host.kill();
        let _ = host.wait();
        let _ = std::fs::remove_dir_all(&scratch);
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
