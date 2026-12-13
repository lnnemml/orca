//! `orcastudio --mcp`, the built binary run as a real process (ADR-027 M2 amendment, items 1 and 3;
//! M2a Part B). Each run gets its own `XDG_RUNTIME_DIR`, `HOME` and `XDG_DATA_HOME` under a scratch
//! directory, and no `DISPLAY`/`WAYLAND_DISPLAY`: a binary that wrongly started the GUI fails fast
//! instead of opening a window, and could not touch the real data dir.
//!
//! Required: stdout carries the server's lines and the relay's own answers, whole lines, and nothing
//! else; with nothing listening at start-up, exactly the one stderr line and exit 2; after a lost
//! socket the relay reconnects (B13 amendment, item 10) and stdin EOF still exits 0.

use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// The relay's one stderr line when the socket cannot be reached (`mcp::server::relay::NOT_RUNNING`).
const NOT_RUNNING: &str = "OrcaStudio is not running, or its MCP server is off";
/// The relay's stderr lines on a loss and on a working reconnect (`relay::LOST`, `relay::RECONNECTED`).
const LOST: &str = "orcastudio --mcp: the connection to OrcaStudio was lost; reconnecting";
const RECONNECTED: &str = "orcastudio --mcp: reconnected to OrcaStudio";
/// The answer to a request in flight when the connection was lost (`relay::OUTCOME_UNKNOWN`).
const OUTCOME_UNKNOWN: &str = "OrcaStudio's MCP connection was lost (the app restarted or MCP was switched off). \
The outcome of this call is unknown: check with list_jobs / get_job before repeating it.";
/// How long a live wait may take.
const SOON: Duration = Duration::from_secs(5);
/// A run that takes longer than this has hung (or started the GUI).
const DEADLINE: Duration = Duration::from_secs(30);

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Scratch {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!("osbin-{tag}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

struct Run {
    code: Option<i32>,
    stdout: Vec<u8>,
    stderr: String,
}

/// Run `orcastudio --mcp` with `runtime_dir` as `XDG_RUNTIME_DIR`, feed it `input`, and keep its
/// stdin open (as a client session does) unless `close_stdin`.
fn run_relay(home: &Path, runtime_dir: &Path, input: &[u8], close_stdin: bool) -> Run {
    let mut child = Command::new(env!("CARGO_BIN_EXE_orcastudio"))
        .arg("--mcp")
        .env("XDG_RUNTIME_DIR", runtime_dir)
        .env("HOME", home.join("home"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the orcastudio binary runs");
    let mut stdin = child.stdin.take().unwrap();
    let _ = stdin.write_all(input);
    let _ = stdin.flush();
    let stdin = if close_stdin {
        drop(stdin);
        None
    } else {
        Some(stdin)
    };
    let mut out = child.stdout.take().unwrap();
    let mut err = child.stderr.take().unwrap();
    let out_reader = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = out.read_to_end(&mut buf);
        buf
    });
    let err_reader = thread::spawn(move || {
        let mut buf = String::new();
        let _ = err.read_to_string(&mut buf);
        buf
    });
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Some(status);
        }
        if started.elapsed() > DEADLINE {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        thread::sleep(Duration::from_millis(20));
    };
    drop(stdin);
    let run = Run { code: status.and_then(|s| s.code()), stdout: out_reader.join().unwrap(), stderr: err_reader.join().unwrap() };
    assert!(status.is_some(), "orcastudio --mcp did not exit within {DEADLINE:?}; stderr: {}", run.stderr);
    run
}

/// Control (Part B): the built `orcastudio --mcp` with no app running. It must exit non-zero (2),
/// write exactly the one stderr line, and write nothing to stdout. Bites on exit 0, on a missing
/// stderr line, on any stdout byte, and on the branch placed after `run()` (the GUI would start).
#[test]
fn with_no_app_running_it_exits_2_with_the_one_stderr_line_and_an_empty_stdout() {
    let scratch = Scratch::new("none");
    let run = run_relay(&scratch.0, &scratch.0, b"", false);
    assert_eq!(run.stdout, b"", "stdout carried something: {:?}", String::from_utf8_lossy(&run.stdout));
    assert_eq!(run.stderr, format!("{NOT_RUNNING}\n"), "stderr must be exactly the one line");
    assert_eq!(run.code, Some(2), "the exit code with nothing listening; stderr: {}", run.stderr);
}

/// A socket path over `sun_path` is refused: one stderr line saying so, non-zero, empty stdout.
#[test]
fn a_refused_socket_path_is_one_stderr_line_and_a_non_zero_exit() {
    let scratch = Scratch::new("long");
    let long = scratch.0.join("r".repeat(120));
    let run = run_relay(&scratch.0, &long, b"", true);
    assert_eq!(run.stdout, b"");
    assert_eq!(run.stderr.lines().count(), 1, "{}", run.stderr);
    assert!(run.stderr.starts_with("orcastudio --mcp: ") && run.stderr.contains("sun_path"), "{}", run.stderr);
    assert_ne!(run.code, Some(0));
    assert!(run.code.is_some());
}

// ----- the relay as a live process (B13) -----

/// `orcastudio --mcp` running, with its stdin open and its stdout read line by line.
struct Live {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: mpsc::Receiver<String>,
    lines: Vec<String>,
    stderr: Arc<Mutex<String>>,
}

impl Live {
    fn spawn(home: &Path) -> Live {
        let mut child = Command::new(env!("CARGO_BIN_EXE_orcastudio"))
            .arg("--mcp")
            .env("XDG_RUNTIME_DIR", home)
            .env("HOME", home.join("home"))
            .env("XDG_DATA_HOME", home.join("data"))
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the orcastudio binary runs");
        let (tx, stdout) = mpsc::channel();
        let out = child.stdout.take().unwrap();
        thread::spawn(move || {
            for line in BufReader::new(out).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let stderr: Arc<Mutex<String>> = Arc::default();
        let mut err = child.stderr.take().unwrap();
        let sink = stderr.clone();
        thread::spawn(move || {
            let mut buf = [0u8; 1024];
            while let Ok(n) = err.read(&mut buf) {
                if n == 0 {
                    break;
                }
                sink.lock().unwrap().push_str(&String::from_utf8_lossy(&buf[..n]));
            }
        });
        Live { stdin: child.stdin.take(), child, stdout, lines: Vec::new(), stderr }
    }

    fn send(&mut self, message: &Value) {
        self.send_raw(&format!("{message}\n"));
    }

    fn send_raw(&mut self, bytes: &str) {
        let stdin = self.stdin.as_mut().unwrap();
        stdin.write_all(bytes.as_bytes()).unwrap();
        stdin.flush().unwrap();
    }

    /// Wait until stdout has carried `n` lines in all; every line must be one JSON message.
    fn stdout_lines(&mut self, n: usize) -> Vec<Value> {
        let deadline = Instant::now() + SOON;
        while self.lines.len() < n {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.stdout.recv_timeout(left) {
                Ok(line) => self.lines.push(line),
                Err(_) => break,
            }
        }
        self.lines.iter().map(|l| serde_json::from_str(l).unwrap_or_else(|_| panic!("not one JSON line: {l:?}"))).collect()
    }

    fn answers(&mut self, id: Value) -> Vec<Value> {
        let n = self.lines.len();
        self.stdout_lines(n).into_iter().filter(|m| m["id"] == id).collect()
    }

    fn stderr_lines(&self) -> Vec<String> {
        self.stderr.lock().unwrap().lines().map(str::to_string).collect()
    }

    fn wait_stderr(&self, line: &str) -> bool {
        let deadline = Instant::now() + SOON;
        while Instant::now() < deadline {
            if self.stderr_lines().iter().any(|l| l == line) {
                return true;
            }
            thread::sleep(Duration::from_millis(20));
        }
        false
    }

    /// Close stdin and wait for the exit code.
    fn close(mut self) -> Option<i32> {
        self.stdin = None;
        let started = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.code();
            }
            if started.elapsed() > DEADLINE {
                let _ = self.child.kill();
                let _ = self.child.wait();
                return None;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
}

/// `$XDG_RUNTIME_DIR/orcastudio` (0700), where the relay looks for `mcp.sock`.
fn socket_dir(scratch: &Scratch) -> PathBuf {
    let dir = scratch.0.join("orcastudio");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    dir
}

/// One line read from `reader` (its `\n` stripped), or `None` at EOF.
fn read_message(reader: &mut BufReader<UnixStream>) -> Option<Value> {
    let mut line = String::new();
    match reader.read_line(&mut line) {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(serde_json::from_str(&line).unwrap()),
    }
}

fn reply(stream: &UnixStream, id: &Value, result: Value) {
    (&*stream).write_all(format!("{}\n", json!({ "jsonrpc": "2.0", "id": id, "result": result })).as_bytes()).unwrap();
}

fn meta() -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {},
        "io.modelcontextprotocol/clientInfo": { "name": "relay-bin", "version": "0" }
    })
}

fn request(id: Value, method: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": { "_meta": meta() } })
}

fn text_of(answer: &Value) -> &str {
    answer["result"]["content"][0]["text"].as_str().unwrap_or_default()
}

/// The M2 amendment's relay check, restated by B13 item 10: the client's line reaches the socket,
/// the server's line reaches stdout unchanged; when the server closes the relay stays (it
/// reconnects), and stdin EOF exits 0 with only the loss line on stderr. NEGATIVE CONTROL
/// (`ctl:bin_eof_ends`): end on socket EOF (`on_server_end` → `Err(RelayEnd::GaveUp)`) → exit 1 → red.
#[test]
fn it_relays_the_servers_lines_and_stays_after_the_server_closes() {
    let scratch = Scratch::new("relay");
    let listener = UnixListener::bind(socket_dir(&scratch).join("mcp.sock")).unwrap();
    let server = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        (&stream).write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{}}\n").unwrap();
        line // the stream and the listener drop here: the server closes
    });

    let mut live = Live::spawn(&scratch.0);
    live.send_raw("{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n");
    assert_eq!(server.join().unwrap(), "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n", "the client's bytes");
    assert_eq!(live.stdout_lines(1), vec![json!({ "jsonrpc": "2.0", "id": 1, "result": {} })]);
    assert_eq!(live.lines, vec!["{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{}}"], "the server's bytes");
    assert!(live.wait_stderr(LOST), "{:?}", live.stderr_lines());
    thread::sleep(Duration::from_millis(1200)); // a few reconnect attempts: still running, silent
    assert_eq!(live.child.try_wait().unwrap(), None, "[ctl:bin_eof_ends] the relay ended on socket EOF");
    let stderr = live.stderr_lines();
    assert_eq!(live.close(), Some(0), "stdin EOF in the gap exits 0");
    assert_eq!(stderr, vec![LOST.to_string()], "no stderr line per attempt");
}

/// B13 item 10, over the real binary and a real socket path: a stateless session survives the server
/// closing and unlinking its socket (as a clean app exit does) and a rebind ~1 s later. The relay
/// replays the kept `server/discover` with its own id, swallows the reply, and the next request is
/// answered; each id once on stdout. NEGATIVE CONTROL (`ctl:bin_reconnect`): no reconnect (end on
/// socket EOF) → the rebound server is never reached → red.
#[test]
fn a_stateless_session_survives_the_server_closing_and_rebinding() {
    let scratch = Scratch::new("rebind");
    let socket = socket_dir(&scratch).join("mcp.sock");
    let first = UnixListener::bind(&socket).unwrap();
    let mut live = Live::spawn(&scratch.0);
    let (a, _) = first.accept().unwrap();
    let mut a_reader = BufReader::new(a.try_clone().unwrap());
    live.send(&request(json!("server-discover-probe-1"), "server/discover"));
    let discover = read_message(&mut a_reader).unwrap();
    reply(&a, &discover["id"], json!({ "supportedVersions": ["2026-07-28"] }));
    live.send(&request(json!(0), "tools/list"));
    let list = read_message(&mut a_reader).unwrap();
    reply(&a, &list["id"], json!({ "tools": [] }));
    assert_eq!(live.stdout_lines(2).len(), 2);

    a.shutdown(Shutdown::Both).unwrap();
    drop((a, a_reader, first));
    std::fs::remove_file(&socket).unwrap(); // ENOENT while the app is away
    assert!(live.wait_stderr(LOST), "{:?}", live.stderr_lines());
    thread::sleep(Duration::from_millis(1000));

    let second = UnixListener::bind(&socket).unwrap();
    let (b, _) = second.accept().unwrap();
    let mut b_reader = BufReader::new(b.try_clone().unwrap());
    b.set_read_timeout(Some(SOON)).unwrap();
    let replay = read_message(&mut b_reader).expect("[ctl:bin_reconnect] the replayed server/discover");
    assert_eq!((replay["id"].clone(), replay["method"].clone()), (json!("relay-replay-1"), json!("server/discover")), "{replay}");
    reply(&b, &replay["id"], json!({ "supportedVersions": ["2026-07-28"] }));
    assert!(live.wait_stderr(RECONNECTED), "{:?}", live.stderr_lines());

    live.send(&request(json!(1), "tools/call"));
    let call = read_message(&mut b_reader).unwrap();
    assert_eq!(call["id"], json!(1));
    reply(&b, &call["id"], json!({ "content": [{ "type": "text", "text": "after the restart" }], "isError": false }));
    let lines = live.stdout_lines(3);
    assert_eq!(lines.len(), 3, "{lines:?}");
    for id in [json!("server-discover-probe-1"), json!(0), json!(1)] {
        assert_eq!(live.answers(id.clone()).len(), 1, "one answer for {id}");
    }
    assert!(lines.iter().all(|m| m["id"] != json!("relay-replay-1")), "the replay's reply is swallowed");
    assert_eq!(text_of(&live.answers(json!(1))[0]), "after the restart");
    assert_eq!(live.stderr_lines(), vec![LOST.to_string(), RECONNECTED.to_string()]);
    assert_eq!(live.close(), Some(0));
}

/// The host facts the drain rests on (B13 amendment item 3: measured 2026-12-13 on this laptop;
/// re-measured here, SIGPIPE ignored as in every Rust binary): after `EPIPE` on a write,
/// `shutdown(SHUT_WR)` succeeds and what the peer wrote stays readable, ending in EOF — or in
/// `ECONNRESET` when the peer closed with our bytes unread.
#[test]
fn the_host_facts_the_drain_rests_on() {
    // The peer read everything we wrote, wrote a line, and closed: EOF.
    let (ours, peer) = UnixStream::pair().unwrap();
    (&ours).write_all(b"q\n").unwrap();
    let mut got = [0u8; 2];
    (&peer).read_exact(&mut got).unwrap();
    (&peer).write_all(b"answer\n").unwrap();
    drop(peer);
    let write = (&ours).write_all(b"next\n").unwrap_err();
    assert_eq!(write.kind(), ErrorKind::BrokenPipe, "{write}");
    ours.shutdown(Shutdown::Write).expect("shutdown(SHUT_WR) after EPIPE succeeds");
    let mut text = String::new();
    let end = BufReader::new(&ours).read_to_string(&mut text);
    assert_eq!((text.as_str(), end.ok()), ("answer\n", Some(7)), "the peer's line, then EOF");

    // The peer closed with our bytes unread: its line, then ECONNRESET.
    let (ours, peer) = UnixStream::pair().unwrap();
    (&ours).write_all(b"unread\n").unwrap();
    (&peer).write_all(b"answer\n").unwrap();
    drop(peer);
    assert_eq!((&ours).write_all(b"next\n").unwrap_err().kind(), ErrorKind::BrokenPipe);
    ours.shutdown(Shutdown::Write).unwrap();
    let mut buf = [0u8; 64];
    let n = (&ours).read(&mut buf).unwrap();
    assert_eq!(&buf[..n], b"answer\n", "the peer's line stays readable");
    let end = (&ours).read(&mut buf);
    assert_eq!(end.map_err(|e| e.kind()), Err(ErrorKind::ConnectionReset), "then ECONNRESET");
}

/// I1 over the real binary, in both endings: a response the server wrote before it closed is
/// forwarded once and not synthesized; a request it never answered gets "outcome unknown" once.
/// (a) EOF: the server read our first line and shut its read side, so our second write fails
/// (`EPIPE`, the write half shuts, the relay keeps reading); it then answers the first and closes.
/// (b) ECONNRESET: the server read only the first of two lines, answered it and closed with the
/// second unread. NEGATIVE CONTROL (`ctl:i1`, as in `relay_tests`: answer every in-flight request at
/// the write error) → id 1 twice in (a) → red.
#[test]
fn a_response_written_before_the_server_closed_is_forwarded_once_in_both_endings() {
    for unread in [false, true] {
        let scratch = Scratch::new(if unread { "reset" } else { "eof" });
        let socket = socket_dir(&scratch).join("mcp.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let mut live = Live::spawn(&scratch.0);
        let (a, _) = listener.accept().unwrap();
        live.send(&request(json!(1), "tools/call"));
        if unread {
            live.send(&request(json!(2), "tools/call"));
        }
        // Read exactly the first line, byte by byte, so a second stays unread in the socket.
        let mut first = Vec::new();
        let mut byte = [0u8; 1];
        while (&a).read_exact(&mut byte).is_ok() && byte[0] != b'\n' {
            first.push(byte[0]);
        }
        let first: Value = serde_json::from_slice(&first).unwrap();
        assert_eq!(first["id"], json!(1));
        if unread {
            thread::sleep(Duration::from_millis(100)); // the second line is in the socket, unread
        } else {
            a.shutdown(Shutdown::Read).unwrap();
            live.send(&request(json!(2), "tools/call")); // EPIPE: in flight, never read
            thread::sleep(Duration::from_millis(200));
        }
        reply(&a, &json!(1), json!({ "content": [{ "type": "text", "text": "real" }], "isError": false }));
        drop((a, listener));
        let lines = live.stdout_lines(2);
        thread::sleep(Duration::from_millis(200));
        let (one, two) = (live.answers(json!(1)), live.answers(json!(2)));
        assert_eq!(one.len(), 1, "[ctl:i1] unread={unread}: {lines:?}");
        assert_eq!(text_of(&one[0]), "real", "unread={unread}");
        assert_eq!(two.len(), 1, "unread={unread}: {lines:?}");
        assert_eq!(text_of(&two[0]), OUTCOME_UNKNOWN, "unread={unread}");
        assert!(live.wait_stderr(LOST));
        assert_eq!(live.close(), Some(0));
    }
}

/// B13 item 1 over the real binary: a partial server line at EOF never reaches stdout; the request
/// gets "outcome unknown" and stderr notes the discarded bytes. NEGATIVE CONTROL (`ctl:partial` as in
/// `relay_tests`) → red.
#[test]
fn a_partial_server_line_at_eof_never_reaches_stdout() {
    let scratch = Scratch::new("partial");
    let listener = UnixListener::bind(socket_dir(&scratch).join("mcp.sock")).unwrap();
    let mut live = Live::spawn(&scratch.0);
    let (a, _) = listener.accept().unwrap();
    live.send(&request(json!(1), "tools/call"));
    let mut reader = BufReader::new(a.try_clone().unwrap());
    assert_eq!(read_message(&mut reader).unwrap()["id"], json!(1));
    let cut = json!({ "jsonrpc": "2.0", "id": 1, "result": { "content": [{ "type": "text", "text": "cut" }] } }).to_string();
    (&a).write_all(cut.as_bytes()).unwrap(); // no `\n`
    thread::sleep(Duration::from_millis(50));
    drop((a, reader, listener));
    let lines = live.stdout_lines(1);
    thread::sleep(Duration::from_millis(200));
    let one = live.answers(json!(1));
    assert_eq!(one.len(), 1, "[ctl:partial] {lines:?}");
    assert_eq!(text_of(&one[0]), OUTCOME_UNKNOWN, "[ctl:partial]");
    let note = format!("orcastudio --mcp: discarded a partial line ({} bytes) from the lost connection", cut.len());
    assert!(live.wait_stderr(&note), "{:?}", live.stderr_lines());
    assert_eq!(live.close(), Some(0));
}
