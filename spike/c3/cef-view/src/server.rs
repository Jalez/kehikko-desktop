//! The pages, served on 127.0.0.1, and what they report back.
//!
//! GET /<name> serves `<pages>/<name>.html` (the Browser module's bench pages, with its timing script inlined
//! first, written by `spike/c3/pages.ts`). POST /report?k=<key> keeps the body under that key. Anything else
//! (the pages' own size beacons) gets an empty answer.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub type Reports = Arc<Mutex<HashMap<String, String>>>;

pub fn start(pages: PathBuf) -> (String, Reports) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let reports: Reports = Arc::new(Mutex::new(HashMap::new()));
    let kept = reports.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let pages = pages.clone();
            let kept = kept.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() {
                    return;
                }
                let mut parts = line.split_whitespace();
                let method = parts.next().unwrap_or("").to_string();
                let target = parts.next().unwrap_or("/").to_string();
                let mut length = 0usize;
                loop {
                    let mut header = String::new();
                    if reader.read_line(&mut header).unwrap_or(0) == 0 || header == "\r\n" {
                        break;
                    }
                    if let Some(v) = header.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = v.trim().parse().unwrap_or(0);
                    }
                }
                let mut body = vec![0u8; length];
                let _ = reader.read_exact(&mut body);
                let mut out = stream;
                let (path, query) = target.split_once('?').unwrap_or((&target, ""));
                if method == "POST" && path == "/report" {
                    let key = query.strip_prefix("k=").unwrap_or("report").to_string();
                    kept.lock().unwrap().insert(key, String::from_utf8_lossy(&body).into_owned());
                    let _ = out.write_all(b"HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n");
                    return;
                }
                let file = pages.join(format!("{}.html", path.trim_start_matches('/')));
                match std::fs::read(&file) {
                    Ok(html) if path.len() > 1 => {
                        let _ = out.write_all(
                            format!("HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n", html.len()).as_bytes(),
                        );
                        let _ = out.write_all(&html);
                    }
                    _ => {
                        let _ = out.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n");
                    }
                }
            });
        }
    });
    (origin, reports)
}
