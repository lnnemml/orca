//! The relay (ADR-027 M2 amendment, item 1; B13 amendment, item 10). Most tests run [`relay_with`]
//! over an injected connector — each connection a `UnixStream::pair`, the test holding the server
//! end — and an injected clock the test advances, so the 60 s, the 5 s drain and the 500 ms retries
//! run without waiting. Every test counts the responses per id on stdout and checks the order the
//! server saw. The built binary is run for real by `tests/mcp_relay_bin.rs`.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};

use super::relay::*;
use super::test_support::{eventually, Scratch};

const SOON: Duration = Duration::from_secs(3);

// ----- the streams -----

/// stdin as a channel: each message is a chunk, and dropping the sender is EOF.
struct ChanReader {
    rx: mpsc::Receiver<Vec<u8>>,
    buf: Vec<u8>,
}

impl Read for ChanReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.buf.is_empty() {
            match self.rx.recv() {
                Ok(chunk) => self.buf = chunk,
                Err(_) => return Ok(0),
            }
        }
        let n = out.len().min(self.buf.len());
        out[..n].copy_from_slice(&self.buf[..n]);
        self.buf.drain(..n);
        Ok(n)
    }
}

fn stdin() -> (mpsc::Sender<Vec<u8>>, ChanReader) {
    let (tx, rx) = mpsc::channel();
    (tx, ChanReader { rx, buf: Vec::new() })
}

/// A shared byte sink for stdout and stderr.
#[derive(Clone, Default)]
struct Sink(Arc<Mutex<Vec<u8>>>);

impl Write for Sink {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Sink {
    fn bytes(&self) -> Vec<u8> {
        self.0.lock().unwrap().clone()
    }
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.bytes()).into_owned()
    }
}

// ----- the injected clock and connector -----

/// Time the test moves. The relay blocks at most 2 ms of real time before it reads it again.
#[derive(Clone, Default)]
struct TestClock(Arc<AtomicU64>);

impl Clock for TestClock {
    fn now(&self) -> Duration {
        Duration::from_millis(self.0.load(Ordering::SeqCst))
    }
    fn max_block(&self) -> Duration {
        Duration::from_millis(2)
    }
}

impl TestClock {
    fn advance(&self, by: Duration) {
        self.0.fetch_add(by.as_millis() as u64, Ordering::SeqCst);
    }
}

/// What a connect does when the test has queued no connection.
#[derive(Clone, Copy)]
enum Otherwise {
    /// `ENOENT`, as when the app has unlinked its socket.
    NotFound,
    /// Accepted and closed at once, as `admit()` refusing or a dying instance.
    AcceptThenClose,
}

struct Scripted {
    queue: mpsc::Receiver<UnixStream>,
    otherwise: Otherwise,
    attempts: Arc<AtomicUsize>,
}

impl Connector for Scripted {
    fn connect(&mut self) -> io::Result<UnixStream> {
        self.attempts.fetch_add(1, Ordering::SeqCst);
        if let Ok(stream) = self.queue.try_recv() {
            return Ok(stream);
        }
        match self.otherwise {
            Otherwise::NotFound => Err(io::ErrorKind::NotFound.into()),
            Otherwise::AcceptThenClose => {
                let (relay_end, server_end) = UnixStream::pair()?;
                drop(server_end);
                Ok(relay_end)
            }
        }
    }
}

// ----- the scripted server -----

type Reply = fn(&Value) -> Option<Value>;

/// Answers every request with a result naming its method (`initialize` with a protocol version).
fn echo(m: &Value) -> Option<Value> {
    let (Some(id), Some(method)) = (m.get("id"), m["method"].as_str()) else { return None };
    let result = if method == "initialize" { json!({ "protocolVersion": "2025-06-18" }) } else { json!({ "method": method }) };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

/// Answers nothing.
fn silent(_: &Value) -> Option<Value> {
    None
}

/// One server end: every line it reads is recorded, `reply` answers it.
struct Server {
    stream: UnixStream,
    seen: Arc<Mutex<Vec<Value>>>,
    eof: Arc<AtomicBool>,
}

impl Server {
    fn new(stream: UnixStream, reply: Reply) -> Server {
        let seen: Arc<Mutex<Vec<Value>>> = Arc::default();
        let eof: Arc<AtomicBool> = Arc::default();
        let (reader, mut writer) = (stream.try_clone().unwrap(), stream.try_clone().unwrap());
        let (record, ended) = (seen.clone(), eof.clone());
        thread::spawn(move || {
            let mut reader = BufReader::new(reader);
            loop {
                let mut line = String::new();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let message = serde_json::from_str(&line).unwrap_or(Value::String(line));
                        record.lock().unwrap().push(message.clone());
                        if let Some(answer) = reply(&message) {
                            let _ = writer.write_all(format!("{answer}\n").as_bytes());
                        }
                    }
                }
            }
            ended.store(true, Ordering::SeqCst);
        });
        Server { stream, seen, eof }
    }

    fn seen(&self) -> Vec<Value> {
        self.seen.lock().unwrap().clone()
    }

    fn seen_ids(&self) -> Vec<Value> {
        self.seen().iter().map(|m| m["id"].clone()).collect()
    }

    fn write(&self, bytes: &str) {
        let _ = (&self.stream).write_all(bytes.as_bytes());
    }

    /// The server goes away: EOF for the relay's reads, `EPIPE` for its writes.
    fn close(&self) {
        let _ = self.stream.shutdown(Shutdown::Both);
    }

    /// The server stops reading but can still write: the relay's next write fails with `EPIPE`.
    fn stop_reading(&self) {
        let _ = self.stream.shutdown(Shutdown::Read);
    }
}

// ----- the relay under test -----

struct Harness {
    input: Option<mpsc::Sender<Vec<u8>>>,
    out: Sink,
    err: Sink,
    clock: TestClock,
    attempts: Arc<AtomicUsize>,
    queue: mpsc::Sender<UnixStream>,
    ended: mpsc::Receiver<RelayEnd>,
}

/// Start the relay with its first connection served by `reply`.
fn start(otherwise: Otherwise, reply: Reply) -> (Harness, Server) {
    let (queue, queued) = mpsc::channel();
    let (relay_end, server_end) = UnixStream::pair().unwrap();
    queue.send(relay_end).unwrap();
    let (input, reader) = stdin();
    let (out, err, clock) = (Sink::default(), Sink::default(), TestClock::default());
    let attempts: Arc<AtomicUsize> = Arc::default();
    let connector = Scripted { queue: queued, otherwise, attempts: attempts.clone() };
    let (tx, ended) = mpsc::channel();
    let (o, e, c) = (out.clone(), err.clone(), clock.clone());
    thread::spawn(move || {
        let _ = tx.send(relay_with(reader, o, e, connector, c));
    });
    let server = Server::new(server_end, reply);
    (Harness { input: Some(input), out, err, clock, attempts, queue, ended }, server)
}

impl Harness {
    fn send(&self, message: &Value) {
        self.send_raw(format!("{message}\n").as_bytes());
    }

    fn send_raw(&self, bytes: &[u8]) {
        self.input.as_ref().unwrap().send(bytes.to_vec()).unwrap();
    }

    /// The next connection attempt gets a fresh server end, answered by `reply`.
    fn next_server(&self, reply: Reply) -> Server {
        let (relay_end, server_end) = UnixStream::pair().unwrap();
        self.queue.send(relay_end).unwrap();
        Server::new(server_end, reply)
    }

    /// stdout's lines; each must be one whole JSON message (I4).
    fn stdout(&self) -> Vec<Value> {
        let text = self.out.text();
        assert!(text.is_empty() || text.ends_with('\n'), "I4: stdout ends mid-line: {text:?}");
        text.lines().map(|l| serde_json::from_str(l).unwrap_or_else(|_| panic!("I4: not a whole JSON line on stdout: {l:?}"))).collect()
    }

    /// The responses stdout carries for `id`.
    fn answers(&self, id: Value) -> Vec<Value> {
        self.stdout().into_iter().filter(|m| m["id"] == id && m.get("method").is_none()).collect()
    }

    fn stderr_lines(&self) -> Vec<String> {
        self.err.text().lines().map(str::to_string).collect()
    }

    fn stderr_count(&self, line: &str) -> usize {
        self.stderr_lines().iter().filter(|l| *l == line).count()
    }

    /// Wait (real time) until the relay has noticed the loss.
    fn wait_lost(&self) {
        assert!(eventually(SOON, || self.stderr_count(LOST) == 1), "the loss is noted once: {:?}", self.stderr_lines());
    }

    /// Move the clock to `to` in 100 ms steps, giving the relay real time at each step.
    fn advance_to(&self, to: Duration) {
        while self.clock.now() < to {
            self.clock.advance(Duration::from_millis(100));
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// Advance past the next reconnect attempt and wait until the relay has made it (the queued
    /// server end is then its connection: a connect and its adoption are one step of the loop).
    fn reconnect(&self) {
        let before = self.attempts.load(Ordering::SeqCst);
        self.clock.advance(RETRY_EVERY + Duration::from_millis(100));
        assert!(eventually(SOON, || self.attempts.load(Ordering::SeqCst) > before), "a reconnect attempt");
    }

    /// [`Harness::reconnect`], then wait until `server` has read `lines` lines.
    fn reconnect_to(&self, server: &Server, lines: usize) {
        self.reconnect();
        assert!(eventually(SOON, || server.seen().len() >= lines), "the new server read {:?}", server.seen());
    }

    /// In the gap only: wait until the relay has handled every line sent so far. An unparseable line
    /// is answered locally, in order, so its answer marks the point.
    fn sync_gap(&self) {
        let before = self.answers(Value::Null).len();
        self.send_raw(b"sync\n");
        assert!(eventually(SOON, || self.answers(Value::Null).len() == before + 1), "the relay handled the lines sent");
    }

    fn ended_within(&self, within: Duration) -> Option<RelayEnd> {
        self.ended.recv_timeout(within).ok()
    }

    fn close_stdin(&mut self) {
        self.input = None;
    }
}

fn meta() -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {},
        "io.modelcontextprotocol/clientInfo": { "name": "relay-test", "version": "0" }
    })
}

/// A stateless `tools/call`, as Claude Code sends it (with `_meta`).
fn call(id: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": { "name": "get_grant", "arguments": {}, "_meta": meta() } })
}

fn request(id: Value, method: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": { "_meta": meta() } })
}

fn discover() -> Value {
    request(json!("server-discover-probe-1"), "server/discover")
}

fn notification(method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "method": method, "params": params })
}

fn text_of(answer: &Value) -> &str {
    answer["result"]["content"][0]["text"].as_str().or(answer["error"]["message"].as_str()).unwrap_or_default()
}

fn is_request(m: &Value) -> bool {
    m.get("id").is_some() && m.get("method").is_some()
}

// ----- unchanged paths -----

/// Control (M2 amendment item 1): exiting 0, or writing no stderr line, when connect fails. And
/// nothing reaches stdout.
#[test]
fn a_failed_connect_writes_one_stderr_line_and_exits_non_zero() {
    let scratch = Scratch::new("relay-down");
    let (out, err) = (Sink::default(), Sink::default());
    let (_tx, input) = stdin();
    let end = relay(input, out.clone(), err.clone(), &scratch.dir.join("absent.sock"));
    assert_eq!(end, RelayEnd::NotRunning);
    assert_eq!(end.code(), 2);
    assert_eq!(String::from_utf8(err.bytes()).unwrap(), format!("{NOT_RUNNING}\n"));
    assert!(out.bytes().is_empty(), "stdout carries MCP lines only");
}

/// Control (M2 amendment item 1; the invariant restated by B13 item 10): writing anything to stdout
/// but the server's lines and the relay's own answers. Over the real socket path: two requests up,
/// the server's lines down byte for byte, and stdin EOF ends the relay with code 0, no stderr.
#[test]
fn stdout_carries_the_servers_lines_byte_for_byte_and_stdin_eof_ends_the_relay() {
    let scratch = Scratch::new("relay-echo");
    let socket = scratch.dir.join("s.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let server = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut writer = stream.try_clone().unwrap();
        let mut seen = Vec::new();
        for line in BufReader::new(stream).lines() {
            let line = line.unwrap();
            writer.write_all(format!("{{\"echo\":{line}}}\n").as_bytes()).unwrap();
            seen.push(line);
        }
        seen // ends on the relay's close
    });

    let (out, err) = (Sink::default(), Sink::default());
    let (tx, input) = stdin();
    let (done, ended) = mpsc::channel();
    let (o, e) = (out.clone(), err.clone());
    thread::spawn(move || {
        let _ = done.send(relay(input, o, e, &socket));
    });
    let (one, two) = (r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#, r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#);
    tx.send(format!("{one}\n").into_bytes()).unwrap();
    tx.send(format!("{two}\n").into_bytes()).unwrap();
    let expected = format!("{{\"echo\":{one}}}\n{{\"echo\":{two}}}\n").into_bytes();
    assert!(eventually(SOON, || out.bytes() == expected), "{:?}", out.text());

    drop(tx); // the client session ends
    let end = ended.recv_timeout(SOON).unwrap();
    assert_eq!((end, end.code()), (RelayEnd::ClientClosed, 0));
    assert_eq!(server.join().unwrap(), vec![one, two], "the relay closed the socket");
    assert_eq!(out.bytes(), expected, "nothing but the server's lines on stdout");
    assert!(err.bytes().is_empty(), "{:?}", err.text());
}

// ----- the loss and the reconnect -----

/// B13 item 10 (replaces `socket_eof_ends_the_relay_while_stdin_is_still_open`): socket EOF starts a
/// reconnect; the relay does not end. NEGATIVE CONTROL (`ctl:eof_ends`): end on socket EOF
/// (`on_server_end` → `Err(RelayEnd::GaveUp)`) → red.
#[test]
fn socket_eof_starts_a_reconnect_while_stdin_is_still_open() {
    let (h, a) = start(Otherwise::NotFound, echo);
    h.send(&request(json!(1), "tools/list"));
    assert!(eventually(SOON, || h.answers(json!(1)).len() == 1));
    a.close();
    h.wait_lost();
    assert_eq!(h.ended_within(Duration::from_millis(100)), None, "[ctl:eof_ends] the relay ended on socket EOF");
    let attempts = h.attempts.load(Ordering::SeqCst);
    h.advance_to(h.clock.now() + Duration::from_secs(2));
    assert!(h.attempts.load(Ordering::SeqCst) >= attempts + 3, "it retries every 500 ms");

    let b = h.next_server(echo);
    h.reconnect();
    h.send(&request(json!(2), "tools/list"));
    assert!(eventually(SOON, || h.answers(json!(2)).len() == 1), "the next request is answered: {:?}", h.stdout());
    assert_eq!(b.seen_ids(), vec![json!(2)]);
    assert_eq!(h.ended_within(Duration::from_millis(50)), None);
}

/// B13 item 10: a stateless session survives a server close and a rebind. The replayed
/// `server/discover` goes first with the relay's own id and its reply is swallowed; the next request
/// is answered; one stderr line for the loss and one for the working reconnect. NEGATIVE CONTROL
/// (`ctl:swallow`): do not recognise the replay's reply (`replay_key` never matches) → its reply
/// reaches stdout / the request is never answered → red.
#[test]
fn a_stateless_session_survives_a_close_and_rebind_and_the_replay_reply_is_swallowed() {
    let (h, a) = start(Otherwise::NotFound, echo);
    h.send(&discover());
    h.send(&request(json!(0), "tools/list"));
    assert!(eventually(SOON, || h.stdout().len() == 2));
    a.close();
    h.wait_lost();

    let b = h.next_server(echo);
    h.reconnect_to(&b, 1);
    let replay = &b.seen()[0];
    assert_eq!((replay["id"].clone(), replay["method"].clone()), (json!("relay-replay-1"), json!("server/discover")), "{replay}");
    assert_eq!(replay["params"], discover()["params"], "the kept line, with only its id replaced");
    assert!(eventually(SOON, || h.stderr_count(RECONNECTED) == 1), "{:?}", h.stderr_lines());

    h.send(&call(json!(1)));
    assert!(eventually(SOON, || h.answers(json!(1)).len() == 1), "[ctl:swallow] {:?}", h.stdout());
    assert!(h.stdout().iter().all(|m| m["id"] != json!("relay-replay-1")), "[ctl:swallow] the replay's reply reached stdout");
    assert_eq!(h.answers(json!("server-discover-probe-1")).len(), 1);
    assert_eq!(h.answers(json!(0)).len(), 1);
    assert_eq!(h.stderr_lines(), vec![LOST.to_string(), RECONNECTED.to_string()], "one line per loss and per working reconnect");
}

/// Answers everything but a `tools/call` with id 4.
fn echo_but_4(m: &Value) -> Option<Value> {
    if m["id"] == json!(4) {
        return None;
    }
    echo(m)
}

/// B13 item 10: legacy mode replays `initialize` with a relay id, swallows its reply, then
/// `notifications/initialized`, then the held requests, in that order; an in-flight `tools/call`
/// lost on the way is answered in the legacy shape (no `resultType`). NEGATIVE CONTROL
/// (`ctl:legacy_order`): flush the held requests before `notifications/initialized` → red.
#[test]
fn legacy_mode_replays_initialize_then_initialized_then_the_held_requests() {
    let (h, a) = start(Otherwise::NotFound, echo_but_4);
    let initialize = json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize",
        "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "t", "version": "0" } } });
    h.send(&initialize);
    assert!(eventually(SOON, || h.answers(json!(0)).len() == 1));
    h.send(&notification("notifications/initialized", json!({})));
    h.send(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }));
    h.send(&json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": { "name": "get_grant", "arguments": {} } }));
    assert!(eventually(SOON, || h.answers(json!(1)).len() == 1 && a.seen().len() == 4));
    a.close();
    h.wait_lost();
    let lost = h.answers(json!(4));
    assert_eq!(lost.len(), 1, "{lost:?}");
    assert_eq!(text_of(&lost[0]), OUTCOME_UNKNOWN);
    assert!(lost[0]["result"].get("resultType").is_none() && lost[0]["result"]["isError"] == json!(true), "the legacy shape: {}", lost[0]);

    h.send(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": "get_grant", "arguments": {} } }));
    h.send(&json!({ "jsonrpc": "2.0", "id": 3, "method": "ping" }));
    h.sync_gap();
    let b = h.next_server(echo);
    h.reconnect_to(&b, 4);
    let methods: Vec<Value> = b.seen().iter().map(|m| m["method"].clone()).collect();
    assert_eq!(methods, vec![json!("initialize"), json!("notifications/initialized"), json!("tools/call"), json!("ping")], "[ctl:legacy_order]");
    assert_eq!(b.seen()[0]["id"], json!("relay-replay-1"));
    assert_eq!(b.seen()[0]["params"], initialize["params"], "the kept initialize, only its id replaced");
    assert_eq!(b.seen_ids()[2..], [json!(2), json!(3)]);
    assert!(eventually(SOON, || h.answers(json!(2)).len() == 1 && h.answers(json!(3)).len() == 1));
    for id in 0..=4 {
        assert_eq!(h.answers(json!(id)).len(), 1, "one answer for id {id}: {:?}", h.stdout());
    }
    assert!(h.stdout().iter().all(|m| m["id"] != json!("relay-replay-1")), "the replay's reply is swallowed");
}

// ----- I1 / I2: at most one answer, never sent again -----

/// I1: a response already sent by the server when the relay's write fails is forwarded once and
/// not synthesized; the request whose write failed gets "outcome unknown" once. NEGATIVE CONTROL
/// (`ctl:i1`): answer every in-flight request at the write error (in `write_to_server`) → id 1 is
/// answered twice → red.
#[test]
fn a_response_read_after_a_failed_write_is_forwarded_once_and_not_synthesized() {
    let (h, a) = start(Otherwise::NotFound, silent);
    h.send(&call(json!(1)));
    assert!(eventually(SOON, || a.seen().len() == 1));
    a.stop_reading();
    h.send(&call(json!(2))); // its write fails: the write half shuts, the relay keeps reading
    thread::sleep(Duration::from_millis(300));
    a.write(&format!("{}\n", json!({ "jsonrpc": "2.0", "id": 1, "result": { "content": [{ "type": "text", "text": "real" }] } })));
    a.close();
    assert!(eventually(SOON, || h.answers(json!(1)).len() + h.answers(json!(2)).len() >= 2));
    thread::sleep(Duration::from_millis(100));
    let (one, two) = (h.answers(json!(1)), h.answers(json!(2)));
    assert_eq!(one.len(), 1, "[ctl:i1] I1: id 1 answered {} times: {one:?}", one.len());
    assert_eq!(text_of(&one[0]), "real", "the server's own response, not a synthesized one");
    assert_eq!(two.len(), 1, "{two:?}");
    assert_eq!(text_of(&two[0]), OUTCOME_UNKNOWN);
    assert_eq!((two[0]["result"]["isError"].clone(), two[0]["result"]["resultType"].clone()), (json!(true), json!("complete")), "a 2026-07-28 tool error");
    assert_eq!(a.seen_ids(), vec![json!(1)], "the server never read id 2");
}

/// The drain is bounded: a write fails, the server never closes; at 5 s the relay closes the socket
/// and answers what was in flight, and a line the server writes later never reaches stdout.
/// NEGATIVE CONTROL (`ctl:drain_bound`): ignore the drain deadline in `on_time` → nothing is answered
/// by 6 s → red.
#[test]
fn a_drain_without_eof_ends_at_five_seconds() {
    let (h, a) = start(Otherwise::NotFound, silent);
    h.send(&call(json!(1)));
    assert!(eventually(SOON, || a.seen().len() == 1));
    a.stop_reading();
    h.send(&call(json!(2)));
    thread::sleep(Duration::from_millis(100));
    h.advance_to(Duration::from_millis(4_800));
    thread::sleep(Duration::from_millis(50));
    assert!(h.answers(json!(1)).is_empty(), "still draining before 5 s");
    h.advance_to(Duration::from_millis(6_000));
    assert!(eventually(SOON, || h.answers(json!(1)).len() == 1 && h.answers(json!(2)).len() == 1), "[ctl:drain_bound] {:?}", h.stdout());
    a.write(&format!("{}\n", json!({ "jsonrpc": "2.0", "id": 1, "result": {} })));
    thread::sleep(Duration::from_millis(100));
    assert_eq!(h.answers(json!(1)).len(), 1, "I1: a late line is never forwarded");
    assert_eq!(text_of(&h.answers(json!(1))[0]), OUTCOME_UNKNOWN);
    h.wait_lost();
}

/// A partial server line at EOF never reaches stdout; a stderr note says so; the request it would
/// have answered gets "outcome unknown". NEGATIVE CONTROL (`ctl:partial`): forward the unended line at
/// EOF (in `read_lines`, `Ok(0)` pushes a `\n` and hands on what it completes) → red.
#[test]
fn a_partial_server_line_at_eof_never_reaches_stdout() {
    let (h, a) = start(Otherwise::NotFound, silent);
    h.send(&call(json!(1)));
    assert!(eventually(SOON, || a.seen().len() == 1));
    let whole = json!({ "jsonrpc": "2.0", "id": 1, "result": { "content": [{ "type": "text", "text": "cut" }] } }).to_string();
    a.write(&whole); // no `\n`
    thread::sleep(Duration::from_millis(50));
    a.close();
    h.wait_lost();
    assert!(eventually(SOON, || !h.answers(json!(1)).is_empty()));
    let one = h.answers(json!(1));
    assert_eq!(one.len(), 1, "[ctl:partial] {one:?}");
    assert_eq!(text_of(&one[0]), OUTCOME_UNKNOWN, "[ctl:partial]");
    let note = format!("orcastudio --mcp: discarded a partial line ({} bytes) from the lost connection", whole.len());
    assert_eq!(h.stderr_count(&note), 1, "{:?}", h.stderr_lines());
}

/// I2: a request whose write started is never sent again — not to the next server either. NEGATIVE
/// CONTROL (`ctl:i2`): on a loss, hold the in-flight requests again instead of answering them (in
/// `lose_connection`) → the next server reads ids 1 and 2 → red.
#[test]
fn a_request_whose_write_failed_is_never_sent_again() {
    let (h, a) = start(Otherwise::NotFound, silent);
    h.send(&call(json!(1)));
    assert!(eventually(SOON, || a.seen().len() == 1));
    a.stop_reading();
    h.send(&call(json!(2)));
    thread::sleep(Duration::from_millis(100));
    a.close();
    h.wait_lost();
    let b = h.next_server(echo);
    h.reconnect();
    h.send(&call(json!(3)));
    assert!(eventually(SOON, || h.answers(json!(3)).len() == 1), "{:?}", h.stdout());
    assert_eq!(b.seen_ids(), vec![json!(3)], "[ctl:i2] I2: the next server read {:?}", b.seen_ids());
    assert_eq!(a.seen_ids(), vec![json!(1)]);
    for id in [1, 2] {
        let answers = h.answers(json!(id));
        assert_eq!(answers.len(), 1, "[ctl:i2] id {id}: {answers:?}");
        assert_eq!(text_of(&answers[0]), OUTCOME_UNKNOWN);
    }
}

// ----- the gap -----

/// B13 items 4 and 6: a server that accepts and closes every time never makes a working connection:
/// the relay gives up at 60 s from the first loss (not before 59.5 s, by 60.5 s), with no reset and
/// no stderr line per attempt. NEGATIVE CONTROL (`ctl:working`): reset the window on every accepted
/// connect (in `attempt`, after `adopt`) → no give-up by 60.5 s → red.
#[test]
fn accept_then_close_every_time_gives_up_at_60_s_without_a_reset() {
    let (h, a) = start(Otherwise::AcceptThenClose, echo);
    h.send(&discover());
    assert!(eventually(SOON, || h.stdout().len() == 1));
    a.close();
    h.wait_lost();
    h.advance_to(Duration::from_millis(59_500));
    thread::sleep(Duration::from_millis(50));
    assert_eq!(h.ended_within(Duration::from_millis(1)), None, "gave up before 60 s");
    assert!(h.attempts.load(Ordering::SeqCst) >= 50, "attempts: {}", h.attempts.load(Ordering::SeqCst));
    h.advance_to(Duration::from_millis(60_500));
    let end = h.ended_within(SOON);
    assert_eq!(end, Some(RelayEnd::GaveUp), "[ctl:working] accepted-then-closed connections reset the window");
    assert_eq!(RelayEnd::GaveUp.code(), 1);
    assert_eq!(h.stderr_lines(), vec![LOST.to_string(), NOT_RUNNING.to_string()], "no line per attempt");
}

/// B13 item 5: stateless and idle — a close and a rebind, the replayed `server/discover` answered,
/// then no client request for over 60 s: still connected, no exit, and the next request is answered.
/// NEGATIVE CONTROL (`ctl:idle_discover`): no `server/discover` replay when nothing is held (in
/// `attempt`) → the connection never becomes working → gives up → red.
#[test]
fn stateless_and_idle_after_a_rebind_stays_connected_past_60_s() {
    let (h, a) = start(Otherwise::NotFound, echo);
    h.send(&discover());
    assert!(eventually(SOON, || h.stdout().len() == 1));
    a.close();
    h.wait_lost();
    let b = h.next_server(echo);
    h.reconnect(); // not waiting for the replay: its absence must be caught by the give-up check below
    thread::sleep(Duration::from_millis(100));
    h.advance_to(Duration::from_secs(75));
    assert_eq!(h.ended_within(Duration::from_millis(100)), None, "[ctl:idle_discover] an idle reconnected session gave up");
    assert!(!b.eof.load(Ordering::SeqCst), "the connection is still open");
    h.send(&call(json!(1)));
    assert!(eventually(SOON, || h.answers(json!(1)).len() == 1));
    assert_eq!(b.seen_ids(), vec![json!("relay-replay-1"), json!(1)]);
}

/// I3: a notification is never the first line on a new connection — not one sent in the gap, nor one
/// sent once connected before any request; after a request it is carried. NEGATIVE CONTROL
/// (`ctl:i3`): forward a notification on a live connection whether or not it has carried a request
/// (drop `c.sent_request` from `forwardable`) → the new server's first line is a notification → red.
#[test]
fn a_notification_is_never_the_first_line_on_a_new_connection() {
    let (h, a) = start(Otherwise::NotFound, echo);
    h.send(&request(json!(0), "tools/list")); // no `server/discover`: nothing to replay
    assert!(eventually(SOON, || h.answers(json!(0)).len() == 1));
    a.close();
    h.wait_lost();
    h.send(&notification("notifications/roots/list_changed", json!({}))); // in the gap
    h.sync_gap();
    let b = h.next_server(echo);
    h.reconnect();
    h.send(&notification("notifications/cancelled", json!({ "requestId": 99 }))); // connected, no request yet
    h.send(&call(json!(1)));
    h.send(&notification("notifications/progress", json!({ "progressToken": 1, "progress": 1 })));
    assert!(eventually(SOON, || b.seen().len() >= 2), "{:?}", b.seen());
    thread::sleep(Duration::from_millis(50));
    let seen = b.seen();
    assert!(is_request(&seen[0]), "[ctl:i3] I3: the first line on the new connection: {}", seen[0]);
    assert_eq!(seen.len(), 2, "[ctl:i3] {seen:?}");
    assert_eq!(seen[1]["method"], json!("notifications/progress"), "a notification after a request is carried");
    let dropped = h.stderr_lines().iter().filter(|l| l.contains("dropped a notification")).count();
    assert_eq!(dropped, 2, "one stderr line per dropped notification: {:?}", h.stderr_lines());
}

/// B13 item 4: a `notifications/cancelled` naming a held request removes it: never sent, never
/// answered. NEGATIVE CONTROL (`ctl:cancel_held`): ignore the cancel (the `Some(i)` arm drops the
/// notification instead) → the next server reads id 1 and stdout answers it → red.
#[test]
fn a_cancel_of_a_held_request_removes_it() {
    let (h, a) = start(Otherwise::NotFound, echo);
    h.send(&request(json!(0), "tools/list"));
    assert!(eventually(SOON, || h.answers(json!(0)).len() == 1));
    a.close();
    h.wait_lost();
    h.send(&call(json!(1)));
    h.send(&call(json!(2)));
    h.send(&notification("notifications/cancelled", json!({ "requestId": 1, "reason": "timeout" })));
    h.sync_gap();
    let b = h.next_server(echo);
    h.reconnect_to(&b, 1);
    assert!(eventually(SOON, || h.answers(json!(2)).len() == 1));
    thread::sleep(Duration::from_millis(50));
    assert_eq!(b.seen_ids(), vec![json!(2)], "[ctl:cancel_held] the cancelled request was sent");
    assert!(h.answers(json!(1)).is_empty(), "[ctl:cancel_held] a cancelled held request gets no response: {:?}", h.answers(json!(1)));
}

/// B13 items 4 and 6: four requests held, a fifth refused "not sent" at once; with no server back,
/// the give-up answers the four "not sent", one stderr line, exit 1. NEGATIVE CONTROL
/// (`ctl:texts`): swap the two texts in `give_up` → red (here and in the next test).
#[test]
fn four_are_held_a_fifth_is_refused_and_the_give_up_answers_them_not_sent() {
    let (h, a) = start(Otherwise::NotFound, echo);
    h.send(&request(json!(0), "tools/list"));
    assert!(eventually(SOON, || h.answers(json!(0)).len() == 1));
    a.close();
    h.wait_lost();
    for id in 1..=4 {
        h.send(&call(json!(id)));
    }
    h.send(&request(json!(5), "ping"));
    assert!(eventually(SOON, || h.answers(json!(5)).len() == 1), "the fifth is answered at once");
    let fifth = &h.answers(json!(5))[0];
    assert_eq!((fifth["error"]["code"].clone(), text_of(fifth)), (json!(-32000), NOT_SENT), "a non-tools/call gets a JSON-RPC error: {fifth}");
    assert!((1..=4).all(|id| h.answers(json!(id)).is_empty()), "the four are held");

    h.advance_to(Duration::from_millis(60_500));
    assert_eq!(h.ended_within(SOON), Some(RelayEnd::GaveUp));
    for id in 1..=4 {
        let answers = h.answers(json!(id));
        assert_eq!(answers.len(), 1, "id {id}: {answers:?}");
        assert_eq!(text_of(&answers[0]), NOT_SENT, "[ctl:texts] id {id}");
        assert_eq!(answers[0]["result"]["isError"], json!(true), "a tools/call gets a tool error result");
    }
    assert_eq!(h.stderr_count(NOT_RUNNING), 1);
}

/// B13 item 6: at the give-up, a request in flight on a connection that never answered gets
/// "outcome unknown" (it was written; it may have run), not "not sent". NEGATIVE CONTROL: `ctl:texts`.
#[test]
fn the_give_up_answers_in_flight_requests_outcome_unknown() {
    let (h, a) = start(Otherwise::NotFound, echo);
    h.send(&request(json!(0), "tools/list"));
    assert!(eventually(SOON, || h.answers(json!(0)).len() == 1));
    a.close();
    h.wait_lost();
    h.send(&call(json!(1)));
    h.send(&call(json!(2)));
    h.sync_gap();
    let b = h.next_server(silent);
    h.reconnect_to(&b, 2);
    assert_eq!(b.seen_ids(), vec![json!(1), json!(2)], "the held requests, in order");
    h.advance_to(Duration::from_millis(60_500));
    assert_eq!(h.ended_within(SOON), Some(RelayEnd::GaveUp));
    for id in [1, 2] {
        let answers = h.answers(json!(id));
        assert_eq!(answers.len(), 1, "id {id}: {answers:?}");
        assert_eq!(text_of(&answers[0]), OUTCOME_UNKNOWN, "[ctl:texts] id {id}");
    }
}

/// B13 item 7: stdin EOF in the gap closes and exits 0. NEGATIVE CONTROL (`ctl:eof_gap`): ignore
/// stdin EOF while there is no connection (`on_client_end` returns `Ok(())` when `conn` is `None`)
/// → no end → red.
#[test]
fn stdin_eof_in_the_gap_exits_0() {
    let (mut h, a) = start(Otherwise::NotFound, echo);
    h.send(&request(json!(0), "tools/list"));
    assert!(eventually(SOON, || h.answers(json!(0)).len() == 1));
    a.close();
    h.wait_lost();
    h.close_stdin();
    let end = h.ended_within(SOON);
    assert_eq!(end, Some(RelayEnd::ClientClosed), "[ctl:eof_gap]");
    assert_eq!(RelayEnd::ClientClosed.code(), 0);
}

/// B13 item 4: an unparseable or batch client line in the gap is answered locally (`-32700` /
/// `-32600`, id null) and never sent to the next connection. NEGATIVE CONTROL (`ctl:local_parse`):
/// drop the line instead of answering it (the `Invalid(code)` arm returns `Ok(())`) → red.
#[test]
fn an_unparseable_line_in_the_gap_is_answered_locally() {
    let (h, a) = start(Otherwise::NotFound, echo);
    h.send(&request(json!(0), "tools/list"));
    assert!(eventually(SOON, || h.answers(json!(0)).len() == 1));
    a.close();
    h.wait_lost();
    h.send_raw(b"not json\n");
    h.send_raw(b"[{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"ping\"}]\n");
    assert!(eventually(SOON, || h.answers(Value::Null).len() == 2), "[ctl:local_parse] {:?}", h.stdout());
    let codes: Vec<Value> = h.answers(Value::Null).iter().map(|m| m["error"]["code"].clone()).collect();
    assert_eq!(codes, vec![json!(-32700), json!(-32600)], "[ctl:local_parse]");
    let b = h.next_server(echo);
    h.reconnect();
    h.send(&call(json!(1)));
    assert!(eventually(SOON, || h.answers(json!(1)).len() == 1));
    assert_eq!(b.seen_ids(), vec![json!(1)], "nothing but the request reached the new connection");
}

/// I4: stdout gets whole lines only, from one writer — a server line split across reads is never
/// interleaved with the relay's own answer written in between. NEGATIVE CONTROL (`ctl:i4`): end a
/// line at every chunk end in `LineSplitter::push` (forward bytes as they arrive) → the server's
/// line reaches stdout in two pieces around the relay's answer → red.
#[test]
fn a_server_line_split_across_reads_is_never_interleaved_with_the_relays_own_answer() {
    let (h, a) = start(Otherwise::NotFound, silent);
    h.send(&call(json!(0)));
    assert!(eventually(SOON, || a.seen().len() == 1));
    let whole = json!({ "jsonrpc": "2.0", "id": 0, "result": { "content": [] } }).to_string();
    let (head, tail) = whole.split_at(20);
    a.write(head);
    thread::sleep(Duration::from_millis(50));
    a.stop_reading();
    h.send(&call(json!(1))); // the write fails: draining, so what follows is held
    thread::sleep(Duration::from_millis(50));
    for id in 2..=5 {
        h.send(&call(json!(id)));
    }
    h.send(&call(json!(6))); // a fifth held: the relay answers it itself, now
    assert!(eventually(SOON, || h.out.text().contains(NOT_SENT)), "{:?}", h.out.text());
    a.write(&format!("{tail}\n"));
    a.close();
    assert!(eventually(SOON, || h.out.text().lines().count() >= 3), "{:?}", h.out.text());
    let lines = h.stdout(); // panics on a line that is not one whole JSON message
    assert_eq!(h.answers(json!(6)).len(), 1, "[ctl:i4] {lines:?}");
    assert_eq!(h.answers(json!(0)), vec![serde_json::from_str::<Value>(&whole).unwrap()], "[ctl:i4] the server's line, whole");
    assert_eq!(text_of(&h.answers(json!(1))[0]), OUTCOME_UNKNOWN);
}

/// Answers everything but a `tools/call` (a long wait the server has not finished).
fn echo_but_calls(m: &Value) -> Option<Value> {
    if m["method"] == json!("tools/call") {
        return None;
    }
    echo(m)
}

/// Refuses `server/discover` with a JSON-RPC error; echoes anything else.
fn refuse_discover(m: &Value) -> Option<Value> {
    if m["method"] == json!("server/discover") {
        return Some(json!({ "jsonrpc": "2.0", "id": m["id"], "error": { "code": -32601, "message": "no" } }));
    }
    echo(m)
}

/// A long `wait_for_jobs` call, stateless.
fn long_wait(id: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call",
        "params": { "name": "wait_for_jobs", "arguments": { "known": { "j1": "running" }, "timeout_s": 600 }, "_meta": meta() } })
}

/// B13 item 13: in stateless mode the kept `server/discover` is replayed first even when a request
/// is held, so a reconnect whose only held request is a long `wait_for_jobs` is working at once: no
/// give-up past 60 s while the wait runs, and the call is answered exactly once when it ends.
/// NEGATIVE CONTROL (`ctl:discover_first`): forward the held requests without the replay when any
/// is held (item 5 as first written) → the connection never becomes working → gives up at 60 s → red.
#[test]
fn a_held_long_wait_after_a_stateless_reconnect_does_not_give_up() {
    let (h, a) = start(Otherwise::NotFound, echo);
    h.send(&discover());
    assert!(eventually(SOON, || h.stdout().len() == 1));
    a.close();
    h.wait_lost();
    h.send(&long_wait(json!(1)));
    h.sync_gap();
    let b = h.next_server(echo_but_calls);
    h.reconnect();
    // Wait only for the held call to reach the new server (in either order), so a missing replay is
    // caught by the give-up check below.
    assert!(eventually(SOON, || b.seen_ids().contains(&json!(1))), "the held call reached the new server: {:?}", b.seen());
    thread::sleep(Duration::from_millis(50));

    h.advance_to(Duration::from_secs(75));
    assert_eq!(h.ended_within(Duration::from_millis(100)), None, "[ctl:discover_first] gave up while the wait ran");
    let methods: Vec<Value> = b.seen().iter().map(|m| m["method"].clone()).collect();
    assert_eq!(methods, vec![json!("server/discover"), json!("tools/call")], "[ctl:discover_first] the replay goes first");
    assert_eq!(b.seen_ids(), vec![json!("relay-replay-1"), json!(1)]);
    assert_eq!(h.stderr_count(RECONNECTED), 1, "{:?}", h.stderr_lines());
    assert!(h.answers(json!(1)).is_empty(), "the wait has not answered yet: {:?}", h.answers(json!(1)));
    b.write(&format!("{}\n", json!({ "jsonrpc": "2.0", "id": 1, "result": { "content": [{ "type": "text", "text": "changed" }] } })));
    assert!(eventually(SOON, || h.answers(json!(1)).len() == 1));
    thread::sleep(Duration::from_millis(50));
    let one = h.answers(json!(1));
    assert_eq!(one.len(), 1, "{one:?}");
    assert_eq!(text_of(&one[0]), "changed", "the server's own answer");
    assert!(h.stdout().iter().all(|m| m["id"] != json!("relay-replay-1")), "the replay's reply is swallowed");
}

/// B13 item 13: a replay that errors, or does not answer within 10 s, closes that connection with
/// the held requests unsent (I2: none was written); the next connection gets the replay and then
/// them, each answered once. NEGATIVE CONTROL (`ctl:failed_replay`): on a replay error, flush the held
/// requests before closing → the refusing server reads them and stdout answers them "outcome
/// unknown" → red.
#[test]
fn a_failed_replay_sends_none_of_the_held_requests_on_that_connection() {
    let (h, a) = start(Otherwise::NotFound, echo);
    h.send(&discover());
    assert!(eventually(SOON, || h.stdout().len() == 1));
    a.close();
    h.wait_lost();
    h.send(&call(json!(1)));
    h.send(&call(json!(2)));
    h.sync_gap();

    let refusing = h.next_server(refuse_discover);
    h.reconnect_to(&refusing, 1);
    assert!(eventually(SOON, || refusing.eof.load(Ordering::SeqCst)), "a refused replay closes the connection");
    assert_eq!(refusing.seen_ids(), vec![json!("relay-replay-1")], "[ctl:failed_replay] a held request reached a refusing server");

    let mute = h.next_server(silent);
    h.reconnect_to(&mute, 1);
    h.advance_to(h.clock.now() + REPLAY_TIMEOUT + Duration::from_millis(200));
    assert!(eventually(SOON, || mute.eof.load(Ordering::SeqCst)), "an unanswered replay closes the connection at 10 s");
    assert_eq!(mute.seen_ids(), vec![json!("relay-replay-2")], "a held request reached a server that never answered the replay");
    assert!(h.answers(json!(1)).is_empty() && h.answers(json!(2)).is_empty(), "[ctl:failed_replay] {:?}", h.stdout());

    let good = h.next_server(echo);
    h.reconnect_to(&good, 3);
    assert_eq!(good.seen_ids(), vec![json!("relay-replay-3"), json!(1), json!(2)]);
    assert!(eventually(SOON, || h.answers(json!(1)).len() == 1 && h.answers(json!(2)).len() == 1), "{:?}", h.stdout());
    for id in [1, 2] {
        assert_eq!(h.answers(json!(id))[0]["result"]["method"], json!("tools/call"), "the good server's answer");
    }
    assert_eq!(h.ended_within(Duration::from_millis(50)), None);
}

/// B13 item 5 (the verifier's V2): with no kept `server/discover`, the window paused on an idle
/// reconnect stays paused while a request sent later is in flight — a long `wait_for_jobs` the
/// server has not answered by 95 s does not make the relay give up — and the call is answered once.
/// NEGATIVE CONTROL (`ctl:pause_until_eof`): resume the window whenever the connection is not idle
/// (`settle` calls `self.window.resume(now)` otherwise) → gives up at about 89 s → red.
#[test]
fn a_paused_window_stays_paused_while_a_later_request_is_in_flight() {
    let (h, a) = start(Otherwise::NotFound, echo);
    h.send(&request(json!(0), "tools/list")); // no `server/discover`: nothing to replay
    assert!(eventually(SOON, || h.answers(json!(0)).len() == 1));
    a.close();
    h.wait_lost();
    let b = h.next_server(echo_but_calls);
    h.reconnect(); // connected, idle: the window pauses
    thread::sleep(Duration::from_millis(50));
    h.advance_to(Duration::from_secs(30));
    h.send(&long_wait(json!(1)));
    assert!(eventually(SOON, || b.seen_ids() == vec![json!(1)]), "{:?}", b.seen());
    h.advance_to(Duration::from_secs(95));
    assert_eq!(h.ended_within(Duration::from_millis(100)), None, "[ctl:pause_until_eof] gave up on a healthy connection");
    assert!(h.answers(json!(1)).is_empty(), "{:?}", h.answers(json!(1)));
    b.write(&format!("{}\n", json!({ "jsonrpc": "2.0", "id": 1, "result": { "content": [{ "type": "text", "text": "changed" }] } })));
    assert!(eventually(SOON, || h.answers(json!(1)).len() == 1));
    thread::sleep(Duration::from_millis(50));
    assert_eq!(h.answers(json!(1)).len(), 1);
    assert_eq!(text_of(&h.answers(json!(1))[0]), "changed");
    assert_eq!(h.stderr_count(RECONNECTED), 1, "the answer made the connection working: {:?}", h.stderr_lines());
}

/// B13 items 4 and 5: the paused window resumes at the next EOF with the time it had already run
/// (≈ 0.6 s here, before the pause), so the give-up comes ≈ 59.4 s after that EOF — not at once
/// (the paused span is not counted) and not a fresh 60 s (a non-working connection does not reset).
/// The request in flight at that EOF is answered "outcome unknown" once.
#[test]
fn a_paused_window_resumes_at_the_next_eof_with_the_time_already_run() {
    let (h, a) = start(Otherwise::NotFound, echo);
    h.send(&request(json!(0), "tools/list"));
    assert!(eventually(SOON, || h.answers(json!(0)).len() == 1));
    a.close();
    h.wait_lost();
    let b = h.next_server(echo_but_calls);
    h.reconnect(); // ≈ 0.6 s run, then paused
    thread::sleep(Duration::from_millis(50));
    h.send(&long_wait(json!(1)));
    assert!(eventually(SOON, || b.seen_ids() == vec![json!(1)]));
    h.advance_to(Duration::from_secs(100));
    b.close(); // EOF at ≈ 100 s: the window resumes
    assert!(eventually(SOON, || h.answers(json!(1)).len() == 1), "{:?}", h.stdout());
    assert_eq!(text_of(&h.answers(json!(1))[0]), OUTCOME_UNKNOWN);
    h.advance_to(Duration::from_secs(158));
    thread::sleep(Duration::from_millis(50));
    assert_eq!(h.ended_within(Duration::from_millis(1)), None, "gave up before ≈ 159.4 s");
    h.advance_to(Duration::from_secs(161));
    assert_eq!(h.ended_within(SOON), Some(RelayEnd::GaveUp), "the resumed window kept its time");
    assert_eq!(h.answers(json!(1)).len(), 1, "I1");
    assert_eq!(h.stderr_count(LOST), 1, "one loss line: the window never reset");
}

/// L1 (I1): a malformed reply for a tracked id (neither `result` nor `error`) is forwarded and ends
/// the id's tracking: the next loss does not answer it again. NEGATIVE CONTROL (`ctl:malformed_reply`):
/// `read_server` treats it as `Other` → it stays tracked → the loss adds "outcome unknown" → id 1
/// answered twice → red.
#[test]
fn a_malformed_reply_for_a_tracked_id_ends_its_tracking() {
    let (h, a) = start(Otherwise::NotFound, silent);
    h.send(&call(json!(1)));
    assert!(eventually(SOON, || a.seen().len() == 1));
    a.write("{\"jsonrpc\":\"2.0\",\"id\":1}\n");
    assert!(eventually(SOON, || h.answers(json!(1)).len() == 1));
    a.close();
    h.wait_lost();
    thread::sleep(Duration::from_millis(100));
    let one = h.answers(json!(1));
    assert_eq!(one.len(), 1, "[ctl:malformed_reply] I1: id 1 answered {} times: {one:?}", one.len());
    assert_eq!(one[0], json!({ "jsonrpc": "2.0", "id": 1 }), "forwarded as is");
}
