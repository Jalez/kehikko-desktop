//! The built binary, on every way out that ends before a window could exist. A message this
//! sends is never a whole valid one: nothing here may open anything.
#![cfg(target_os = "macos")]

use std::io::Write;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const HELPER: &str = env!("CARGO_BIN_EXE_kehikko-page");

fn start(args: &[&str]) -> Child {
    Command::new(HELPER)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

/// How it ended: code, stdout, stderr. Fails the test rather than wait for ever.
fn ended(mut child: Child) -> (Option<i32>, String, String) {
    let until = Instant::now() + Duration::from_secs(8);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > until {
            let _ = child.kill();
            panic!("it did not end");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let out = child.wait_with_output().unwrap();
    (
        out.status.code(),
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
    )
}

fn sent(bytes: &[u8]) -> (Option<i32>, String, String) {
    let mut child = start(&[]);
    let mut stdin = child.stdin.take().unwrap();
    let _ = stdin.write_all(bytes);
    drop(stdin);
    ended(child)
}

fn refused(bytes: &[u8], word: &str) {
    assert_eq!(
        sent(bytes),
        (
            Some(2),
            format!("failed: the message was {word}\n"),
            format!("{word}\n")
        )
    );
}

#[test]
fn a_message_that_is_not_one_is_refused_in_a_word() {
    refused(b"", "cut-short");
    refused(b"hello\n", "malformed");
    refused(b"{\"title\":\"t\",\"html\":\"<p>\"}\n", "malformed");
    refused(b"kehikko-page 2 1 1\nab", "malformed");
    refused(b"kehikko-page 1 1 0\na", "empty");
    refused(b"kehikko-page 1 0 5242881\n", "too-big");
    refused(b"kehikko-page 1 1025 1\n", "too-big");
    refused(b"kehikko-page 1 5 5\nHello", "cut-short");
    refused(b"kehikko-page 1 1 1\na\xff", "not-text");
    refused(&[b'x'; 100_000], "malformed");
}

#[test]
fn an_argument_is_refused() {
    let child = start(&["--help"]);
    let (code, out, err) = ended(child);
    assert_eq!(code, Some(64));
    assert_eq!(out, "failed: it takes no arguments\n");
    assert_eq!(err, "usage\n");
}

#[test]
fn a_signal_ends_it_in_words_while_it_waits() {
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        let mut child = start(&[]);
        let mut stdin = child.stdin.take().unwrap();
        // Half a message: it is past the start, waiting for the rest.
        stdin.write_all(b"kehikko-page 1 5 5\nHel").unwrap();
        // The watch is set before the message is read; this is only for a slow start.
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(unsafe { libc::kill(child.id() as i32, signal) }, 0);
        assert_eq!(ended(child), (Some(0), "closed\n".into(), String::new()));
        drop(stdin);
    }
}

#[test]
fn it_goes_when_its_parent_dies_though_stdin_is_still_open() {
    // A shell starts it with this test's pipe as its stdin, says its pid and dies. The pipe
    // stays open here, so only the parent's death can end it.
    let mut pipe = [0; 2];
    assert_eq!(unsafe { libc::pipe(pipe.as_mut_ptr()) }, 0);
    let mut shell = Command::new("/bin/sh")
        .arg("-c")
        .arg(format!(
            "{HELPER} <&{} >/dev/null 2>&1 & echo $!; sleep 1; exit 0",
            pipe[0]
        ))
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    std::io::BufRead::read_line(
        &mut std::io::BufReader::new(shell.stdout.take().unwrap()),
        &mut line,
    )
    .unwrap();
    let pid: i32 = line.trim().parse().unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(
        unsafe { libc::kill(pid, 0) },
        0,
        "it waits while the shell lives"
    );
    shell.wait().unwrap();
    let until = Instant::now() + Duration::from_secs(6);
    while unsafe { libc::kill(pid, 0) } == 0 {
        if Instant::now() > until {
            unsafe { libc::kill(pid, libc::SIGKILL) };
            panic!("it outlived its parent");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    unsafe {
        libc::close(pipe[0]);
        libc::close(pipe[1]);
    }
}

#[test]
fn a_closed_stdout_does_not_keep_it() {
    let mut child = start(&[]);
    drop(child.stdout.take());
    drop(child.stdin.take());
    let until = Instant::now() + Duration::from_secs(6);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert_eq!(status.code(), Some(2));
            break;
        }
        if Instant::now() > until {
            let _ = child.kill();
            panic!("it did not end");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}
