//! The `orcastudio --mcp` relay (ADR-027 decision 2, "The relay"; M2 amendment, item 3; B13
//! amendment): stdin → the app's socket → stdout, newline-delimited JSON-RPC both ways. It is
//! **framing-aware and keeps the client's session across a lost socket**, and it still holds **no
//! guard**: no tool logic, no permission, nothing about jobs. Every check stays on the server.
//!
//! **Invariants** (B13 amendment):
//! - (I1) **At most one response per client id, ever.** A response read from the socket is forwarded
//!   and the id leaves the in-flight set; the relay answers only ids still in flight when the
//!   connection is gone, and it closes the socket (dropping whatever it still holds of it) before it
//!   writes any such answer.
//! - (I2) **A request is either held (not one byte of it written) or in flight (its write
//!   started); an in-flight request is never sent again.** It joins the in-flight set before its
//!   write starts; a lost connection answers it "outcome unknown" ([`OUTCOME_UNKNOWN`]).
//! - (I3) **The first line on a new connection is always a request** (a notification first closes
//!   the connection — measured): a notification is written only after a request on that connection.
//! - (I4) **stdout has one writer and receives whole lines only**: this module's event loop, one
//!   `write_all` of one complete line at a time.
//!
//! **The loss.** Only the read side declares it (EOF or a read error). A write error shuts the write
//! half and the relay keeps reading until EOF, at most [`DRAIN_AT_MOST`], forwarding every complete
//! response; a partial trailing line is discarded with a stderr note.
//!
//! **The gap.** It retries `connect` every [`RETRY_EVERY`]. Client requests are held in order, at
//! most [`HELD_AT_MOST`] (a fifth is answered [`NOT_SENT`]); notifications are dropped, except a
//! `notifications/cancelled` naming a held request, which removes it (no response); a line that is
//! not a message is answered locally (`-32700` / `-32600`). A connection is **working** once it has
//! delivered a response; [`GIVE_UP_AFTER`] runs from the first loss and resets only on a working
//! connection. On reconnect it replays the handshake first, held requests or not (B13 item 13): in
//! legacy mode the kept `initialize` (then `notifications/initialized` if it was sent), in stateless
//! mode the kept `server/discover`, each with its own id (`relay-replay-<n>`) and its reply
//! swallowed; only then the held requests. A replay that errors or does not answer within
//! [`REPLAY_TIMEOUT`] closes the connection (a failed attempt) and the held requests stay held.
//! Giving up answers every held request [`NOT_SENT`], writes [`NOT_RUNNING`] to stderr and exits 1.
//!
//! **Unchanged.** stdin EOF closes the socket and exits 0 (also in the gap). The first `connect` at
//! start-up still fails fast: one stderr line, [`NOT_RUNNING`], exit 2. stdout carries the server's
//! lines and the relay's own answers, whole lines; every diagnostic goes to stderr, at most one line
//! per loss, per working reconnect, per give-up and per dropped message — never one per attempt.
//!
//! [`relay`] runs over the process's streams and socket path; [`relay_with`] takes an injected
//! [`Connector`] and [`Clock`], so a test runs the 60 s and the 5 s without waiting.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::relay_wire::{self as wire, ClientLine, LineSplitter, Request, ServerLine};
use super::REQUESTS_PER_CONNECTION;

/// The one stderr line when the socket cannot be reached, at start-up or on giving up.
pub const NOT_RUNNING: &str = "OrcaStudio is not running, or its MCP server is off";

/// The answer to a request that was in flight when the connection was lost. A `create_job` runs as a
/// detached task and may have completed, so it never says "failed".
pub const OUTCOME_UNKNOWN: &str = "OrcaStudio's MCP connection was lost (the app restarted or MCP was switched off). \
The outcome of this call is unknown: check with list_jobs / get_job before repeating it.";

/// The answer to a request that was never written: a fifth held one, or every held one on giving up.
pub const NOT_SENT: &str = "Not sent: OrcaStudio's MCP connection is down (the app is restarting or MCP is \
switched off). Nothing was done; try again later.";

/// How often the relay tries to reconnect.
pub const RETRY_EVERY: Duration = Duration::from_millis(500);
/// How long the relay tries without a working connection, from the first loss.
pub const GIVE_UP_AFTER: Duration = Duration::from_secs(60);
/// How long it keeps reading after a write error, waiting for EOF.
pub const DRAIN_AT_MOST: Duration = Duration::from_secs(5);
/// How long a replayed `initialize` / `server/discover` may take to answer.
pub const REPLAY_TIMEOUT: Duration = Duration::from_secs(10);
/// Requests held in the gap: the server's per-connection permits (more would only earn "busy").
pub const HELD_AT_MOST: usize = REQUESTS_PER_CONNECTION;
/// The relay's own ids for a replayed request: this, then a counter for the process's life.
pub const REPLAY_ID_PREFIX: &str = "relay-replay-";

/// The stderr line on a loss.
pub const LOST: &str = "orcastudio --mcp: the connection to OrcaStudio was lost; reconnecting";
/// The stderr line on a working reconnect.
pub const RECONNECTED: &str = "orcastudio --mcp: reconnected to OrcaStudio";

/// How the relay ended. Each maps to an exit code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelayEnd {
    /// stdin reached EOF: the client ended the session. Exit 0.
    ClientClosed,
    /// The connection was lost and no working one came back within [`GIVE_UP_AFTER`]. Exit 1.
    GaveUp,
    /// The socket could not be reached at start-up. Exit 2.
    NotRunning,
    /// stdin or stdout failed. Exit 1.
    Failed,
}

impl RelayEnd {
    pub fn code(self) -> u8 {
        match self {
            RelayEnd::ClientClosed => 0,
            RelayEnd::GaveUp | RelayEnd::Failed => 1,
            RelayEnd::NotRunning => 2,
        }
    }
}

impl From<RelayEnd> for ExitCode {
    fn from(end: RelayEnd) -> Self {
        ExitCode::from(end.code())
    }
}

/// Opens a connection to the server.
pub trait Connector {
    fn connect(&mut self) -> io::Result<UnixStream>;
}

/// The production connector: the app's socket path.
pub struct SocketPath(pub PathBuf);

impl Connector for SocketPath {
    fn connect(&mut self) -> io::Result<UnixStream> {
        UnixStream::connect(&self.0)
    }
}

/// The relay's time: `now` since an arbitrary start, and the longest real time one wait may block
/// before `now` is read again (a test clock that jumps needs short waits).
pub trait Clock {
    fn now(&self) -> Duration;
    fn max_block(&self) -> Duration;
}

/// The production clock: monotonic time since the relay started.
pub struct SystemClock(Instant);

impl SystemClock {
    pub fn start() -> SystemClock {
        SystemClock(Instant::now())
    }
}

impl Clock for SystemClock {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }
    fn max_block(&self) -> Duration {
        Duration::from_secs(3600)
    }
}

/// Relay `stdin` → the socket at `socket_path` → `stdout` until stdin ends or the relay gives up.
pub fn relay<I, O, E>(stdin: I, stdout: O, stderr: E, socket_path: &Path) -> RelayEnd
where
    I: Read + Send + 'static,
    O: Write,
    E: Write,
{
    relay_with(stdin, stdout, stderr, SocketPath(socket_path.to_path_buf()), SystemClock::start())
}

/// [`relay`] over an injected connector and clock.
pub fn relay_with<I, O, E, C, K>(stdin: I, stdout: O, mut stderr: E, mut connector: C, clock: K) -> RelayEnd
where
    I: Read + Send + 'static,
    O: Write,
    E: Write,
    C: Connector,
    K: Clock,
{
    let Ok(first) = connector.connect() else {
        let _ = writeln!(stderr, "{NOT_RUNNING}");
        return RelayEnd::NotRunning;
    };
    let (events_tx, events) = mpsc::channel();
    let now = clock.now();
    let mut relay = Relay {
        stdout,
        stderr,
        connector,
        clock,
        events,
        events_tx: events_tx.clone(),
        conn: None,
        held: VecDeque::new(),
        handshake: Handshake::Stateless,
        discover: None,
        initialized_line: None,
        conns: 0,
        replays: 0,
        next_attempt: now,
        window: Window::default(),
    };
    if let Err(e) = relay.adopt(first) {
        relay.note(&format!("orcastudio --mcp: cannot use the socket: {e}"));
        return RelayEnd::Failed;
    }
    // Detached: a blocked stdin read cannot be interrupted, and the process exits after we return.
    thread::spawn(move || {
        let (_, end) = read_lines(stdin, |line| events_tx.send(Event::Client(line)).is_ok());
        let _ = events_tx.send(Event::ClientEnd(end));
    });
    relay.run()
}

/// What the reader threads tell the event loop.
enum Event {
    /// One client line, without its `\n`.
    Client(Vec<u8>),
    /// stdin ended: EOF, or a read error.
    ClientEnd(io::Result<()>),
    /// One line from connection `conn`, without its `\n`.
    Server { conn: u64, line: Vec<u8> },
    /// Connection `conn` reached EOF or a read error, leaving `partial` bytes of an unended line.
    ServerEnd { conn: u64, partial: usize },
}

/// Where the current connection is.
enum Phase {
    /// Forwarding both ways.
    Live,
    /// A replayed request is out; client requests are held until its reply.
    Replaying { deadline: Duration },
    /// A write failed and the write half is shut; reading until EOF, at most until `deadline`.
    Draining { deadline: Duration },
}

impl Phase {
    fn deadline(&self) -> Option<Duration> {
        match self {
            Phase::Live => None,
            Phase::Replaying { deadline } | Phase::Draining { deadline } => Some(*deadline),
        }
    }
}

struct Conn {
    id: u64,
    stream: UnixStream,
    phase: Phase,
    /// Requests whose write started on this connection, in order (I2).
    in_flight: Vec<Request>,
    /// The id key of the replayed request still unanswered: its reply is swallowed.
    replay_key: Option<String>,
    /// A request has been written on this connection (I3).
    sent_request: bool,
    /// This connection has delivered a response.
    working: bool,
}

/// How the client runs its session (B13 amendment, item 2).
enum Handshake {
    /// No `initialize` answered: each request carries its own `_meta` (Claude Code 2.1.318, measured).
    Stateless,
    /// An `initialize` forwarded on a live connection got a success reply: that request, and the
    /// version the server agreed.
    Legacy { initialize: Value, version: Option<String> },
}

/// The [`GIVE_UP_AFTER`] window: open from the first loss until a working connection resets it.
/// Paused once connected and idle with nothing to replay, it resumes only at the next EOF
/// ([`Window::open`]), keeping the time already run (B13 amendment, items 4 and 5).
#[derive(Default)]
struct Window {
    since: Option<Duration>,
    paused_at: Option<Duration>,
}

impl Window {
    /// A loss at `now`: open it, or resume it if paused (the only place a pause ends); true when it
    /// was closed: a new loss.
    fn open(&mut self, now: Duration) -> bool {
        self.resume(now);
        let opened = self.since.is_none();
        self.since.get_or_insert(now);
        opened
    }

    fn pause(&mut self, now: Duration) {
        if self.since.is_some() && self.paused_at.is_none() {
            self.paused_at = Some(now);
        }
    }

    fn resume(&mut self, now: Duration) {
        if let (Some(since), Some(paused_at)) = (self.since, self.paused_at.take()) {
            self.since = Some(since + now.saturating_sub(paused_at));
        }
    }

    /// Close it; true when it was open.
    fn reset(&mut self) -> bool {
        let was_open = self.since.is_some();
        *self = Window::default();
        was_open
    }

    fn deadline(&self) -> Option<Duration> {
        match self.paused_at {
            Some(_) => None,
            None => self.since.map(|since| since + GIVE_UP_AFTER),
        }
    }
}

/// Stop the event loop with this end.
type Step = Result<(), RelayEnd>;

struct Relay<O, E, C, K> {
    stdout: O,
    stderr: E,
    connector: C,
    clock: K,
    events: Receiver<Event>,
    /// Handed to each connection's reader thread.
    events_tx: Sender<Event>,
    conn: Option<Conn>,
    /// Requests not one byte of which was written, in order (I2).
    held: VecDeque<Request>,
    handshake: Handshake,
    /// The client's last forwarded `server/discover`: what an idle stateless reconnect replays.
    discover: Option<Value>,
    /// The client's `notifications/initialized`, when forwarded after the last `initialize`.
    initialized_line: Option<Vec<u8>>,
    /// Connection ids handed out.
    conns: u64,
    /// Replay ids handed out.
    replays: u64,
    next_attempt: Duration,
    window: Window,
}

impl<O: Write, E: Write, C: Connector, K: Clock> Relay<O, E, C, K> {
    fn run(mut self) -> RelayEnd {
        loop {
            let now = self.clock.now();
            if let Err(end) = self.on_time(now) {
                return end;
            }
            let max_block = self.clock.max_block();
            let wait = self.next_deadline().map_or(max_block, |at| at.saturating_sub(now).min(max_block));
            let event = match self.events.recv_timeout(wait) {
                Ok(event) => event,
                Err(RecvTimeoutError::Timeout) => continue,
                // Not reachable: `self.events_tx` is a live sender.
                Err(RecvTimeoutError::Disconnected) => return RelayEnd::Failed,
            };
            let now = self.clock.now();
            let step = match event {
                Event::Client(line) => self.on_client(now, line),
                Event::ClientEnd(end) => self.on_client_end(end),
                Event::Server { conn, line } => self.on_server(now, conn, line),
                Event::ServerEnd { conn, partial } => self.on_server_end(now, conn, partial),
            };
            if let Err(end) = step {
                return end;
            }
            self.settle(now);
        }
    }

    // ----- time -----

    fn on_time(&mut self, now: Duration) -> Step {
        match self.conn.as_ref().map(|c| c.phase.deadline()) {
            // A replay unanswered, or a drain without EOF: the connection is closed (a failed attempt).
            Some(Some(at)) if now >= at => self.lose_connection(now, 0)?,
            None if now >= self.next_attempt => self.attempt(now),
            _ => {}
        }
        self.settle(now);
        match self.window.deadline() {
            Some(at) if now >= at => Err(self.give_up()),
            _ => Ok(()),
        }
    }

    fn next_deadline(&self) -> Option<Duration> {
        let phase = match &self.conn {
            Some(conn) => conn.phase.deadline(),
            None => Some(self.next_attempt),
        };
        [phase, self.window.deadline()].into_iter().flatten().min()
    }

    /// Pause the window once connected and idle with nothing to replay (a stateless client that
    /// never sent `server/discover`). It stays paused — a request sent afterwards does not resume it —
    /// until the next EOF (`lose_connection` → [`Window::open`]) or a working connection resets it
    /// (B13 amendment, item 5).
    fn settle(&mut self, now: Duration) {
        let idle_without_replay = matches!(self.handshake, Handshake::Stateless)
            && self.discover.is_none()
            && self.held.is_empty()
            && self.conn.as_ref().is_some_and(|c| matches!(c.phase, Phase::Live) && c.in_flight.is_empty());
        if idle_without_replay {
            self.window.pause(now);
        }
    }

    // ----- connections -----

    /// Take `stream` as the current connection, with its reader thread.
    fn adopt(&mut self, stream: UnixStream) -> io::Result<()> {
        let reader = stream.try_clone()?;
        self.conns += 1;
        let id = self.conns;
        let events = self.events_tx.clone();
        thread::spawn(move || {
            let (partial, _) = read_lines(reader, |line| events.send(Event::Server { conn: id, line }).is_ok());
            let _ = events.send(Event::ServerEnd { conn: id, partial });
        });
        self.conn = Some(Conn {
            id,
            stream,
            phase: Phase::Live,
            in_flight: Vec::new(),
            replay_key: None,
            sent_request: false,
            working: false,
        });
        Ok(())
    }

    /// One reconnect attempt. A refused connect, or a socket that cannot be read, is a failed
    /// attempt: no stderr line.
    fn attempt(&mut self, now: Duration) {
        self.next_attempt = now + RETRY_EVERY;
        let Ok(stream) = self.connector.connect() else { return };
        if self.adopt(stream).is_err() {
            return;
        }
        // The kept handshake goes first, held requests or not (B13 items 5 and 13): its reply makes the
        // connection working at once, even when a held request is a long wait. No kept
        // `server/discover` (stateless): the held requests go at once.
        let replay = match &self.handshake {
            Handshake::Legacy { initialize, .. } => Some(initialize.clone()),
            Handshake::Stateless => self.discover.clone(),
        };
        match replay {
            Some(message) => self.send_replay(now, &message),
            None => self.flush_held(now),
        }
    }

    /// Send `message` with the relay's own id; its reply is swallowed.
    fn send_replay(&mut self, now: Duration, message: &Value) {
        self.replays += 1;
        let id = Value::String(format!("{REPLAY_ID_PREFIX}{}", self.replays));
        let Some(conn) = self.conn.as_mut() else { return };
        conn.phase = Phase::Replaying { deadline: now + REPLAY_TIMEOUT };
        conn.replay_key = Some(wire::id_key(&id));
        conn.sent_request = true;
        self.write_to_server(now, &wire::with_id(message, &id));
    }

    /// The reply to a replayed request. An error closes the connection (a failed attempt); a result
    /// makes it working, then `notifications/initialized` (legacy, if it was sent) and the held
    /// requests follow, in that order.
    fn replayed(&mut self, now: Duration, ok: bool, protocol_version: Option<String>) -> Step {
        if !ok {
            return self.lose_connection(now, 0);
        }
        if let Some(conn) = self.conn.as_mut() {
            conn.phase = Phase::Live;
        }
        self.mark_working();
        if let Handshake::Legacy { version, .. } = &mut self.handshake {
            if protocol_version.is_some() {
                *version = protocol_version;
            }
            if let Some(line) = self.initialized_line.clone() {
                self.write_to_server(now, &ended(&line));
            }
        }
        self.flush_held(now);
        Ok(())
    }

    /// Forward the held requests in order while the connection stays live.
    fn flush_held(&mut self, now: Duration) {
        while self.is_live() {
            let Some(request) = self.held.pop_front() else { break };
            self.forward_request(now, request);
        }
    }

    /// The connection is gone: close it first (I1), note the loss, answer every request in flight
    /// "outcome unknown" (I2: none is sent again).
    fn lose_connection(&mut self, now: Duration, partial: usize) -> Step {
        let Some(conn) = self.conn.take() else { return Ok(()) };
        let _ = conn.stream.shutdown(Shutdown::Both);
        if self.window.open(now) {
            self.note(LOST);
        }
        if partial > 0 {
            self.note(&format!("orcastudio --mcp: discarded a partial line ({partial} bytes) from the lost connection"));
        }
        let legacy = self.legacy_version();
        for request in &conn.in_flight {
            self.emit(&wire::answer(request, OUTCOME_UNKNOWN, legacy.as_deref()))?;
        }
        self.next_attempt = now + RETRY_EVERY;
        Ok(())
    }

    fn mark_working(&mut self) {
        let Some(conn) = self.conn.as_mut() else { return };
        if conn.working {
            return;
        }
        conn.working = true;
        if self.window.reset() {
            self.note(RECONNECTED);
        }
    }

    /// Give up: close the connection, answer what is in flight "outcome unknown" and what is held
    /// "not sent", one stderr line.
    fn give_up(&mut self) -> RelayEnd {
        let legacy = self.legacy_version();
        let mut answers = Vec::new();
        if let Some(conn) = self.conn.take() {
            let _ = conn.stream.shutdown(Shutdown::Both);
            answers.extend(conn.in_flight.iter().map(|r| wire::answer(r, OUTCOME_UNKNOWN, legacy.as_deref())));
        }
        answers.extend(self.held.drain(..).map(|r| wire::answer(&r, NOT_SENT, legacy.as_deref())));
        let answered = answers.iter().try_for_each(|line| self.emit(line));
        let _ = writeln!(self.stderr, "{NOT_RUNNING}");
        match answered {
            Ok(()) => RelayEnd::GaveUp,
            Err(end) => end,
        }
    }

    // ----- client lines -----

    fn on_client(&mut self, now: Duration, line: Vec<u8>) -> Step {
        if line.is_empty() {
            return Ok(()); // a blank line carries no message
        }
        let forwardable = self.is_live() && self.conn.as_ref().is_some_and(|c| c.sent_request);
        match wire::read_client(&line) {
            ClientLine::Request(request) if self.is_live() => {
                self.forward_request(now, request);
                Ok(())
            }
            ClientLine::Request(request) => self.hold(request),
            ClientLine::Notification { method, .. } if forwardable => {
                if method == wire::INITIALIZED {
                    self.initialized_line = Some(line.clone());
                }
                self.write_to_server(now, &ended(&line));
                Ok(())
            }
            ClientLine::Notification { method, cancels } => {
                match cancels.and_then(|id| self.held.iter().position(|r| r.key == wire::id_key(&id))) {
                    // The client gave up on a request never sent: it leaves the hold, unanswered.
                    Some(i) => drop(self.held.remove(i)),
                    None => self.note(&format!("orcastudio --mcp: dropped a notification ({method}): the connection is down or has carried no request yet")),
                }
                Ok(())
            }
            ClientLine::Response | ClientLine::Invalid(_) if forwardable => {
                self.write_to_server(now, &ended(&line));
                Ok(())
            }
            ClientLine::Response => {
                self.note("orcastudio --mcp: dropped a client response: the connection is down or has carried no request yet");
                Ok(())
            }
            ClientLine::Invalid(code) => self.emit(&wire::invalid_line(code)),
        }
    }

    fn on_client_end(&mut self, end: io::Result<()>) -> Step {
        if let Some(conn) = self.conn.take() {
            let _ = conn.stream.shutdown(Shutdown::Both);
        }
        match end {
            Ok(()) => Err(RelayEnd::ClientClosed),
            Err(e) => {
                self.note(&format!("orcastudio --mcp: relay failed: {e}"));
                Err(RelayEnd::Failed)
            }
        }
    }

    /// Hold a request for the next connection, or answer it "not sent" when the hold is full.
    fn hold(&mut self, request: Request) -> Step {
        if self.held.len() >= HELD_AT_MOST {
            let legacy = self.legacy_version();
            return self.emit(&wire::answer(&request, NOT_SENT, legacy.as_deref()));
        }
        self.held.push_back(request);
        Ok(())
    }

    /// Write a request on the live connection. It is in flight before its first byte (I2).
    fn forward_request(&mut self, now: Duration, request: Request) {
        match request.method.as_str() {
            wire::DISCOVER => self.discover = Some(request.message.clone()),
            wire::INITIALIZE => self.initialized_line = None,
            _ => {}
        }
        let bytes = ended(&request.line);
        let Some(conn) = self.conn.as_mut() else {
            // Not reachable (callers check `is_live`); held, so it is not lost.
            self.held.push_front(request);
            return;
        };
        conn.in_flight.push(request);
        conn.sent_request = true;
        self.write_to_server(now, &bytes);
    }

    /// Write one line to the connection. A write error shuts the write half and starts the drain;
    /// only the read side declares the loss.
    fn write_to_server(&mut self, now: Duration, line: &[u8]) {
        let Some(conn) = self.conn.as_mut() else { return };
        if conn.stream.write_all(line).is_err() {
            let _ = conn.stream.shutdown(Shutdown::Write);
            conn.phase = Phase::Draining { deadline: now + DRAIN_AT_MOST };
        }
    }

    // ----- server lines -----

    fn on_server(&mut self, now: Duration, conn_id: u64, line: Vec<u8>) -> Step {
        let Some(conn) = self.conn.as_mut().filter(|c| c.id == conn_id) else {
            // A closed connection's line: dropped with the connection (I1).
            return Ok(());
        };
        let ServerLine::Response { key, ok, protocol_version } = wire::read_server(&line) else {
            return self.emit(&ended(&line));
        };
        if conn.replay_key.as_deref() == Some(key.as_str()) {
            conn.replay_key = None;
            return match conn.phase {
                Phase::Replaying { .. } => self.replayed(now, ok, protocol_version),
                _ => Ok(()),
            };
        }
        let answered = conn.in_flight.iter().position(|r| r.key == key).map(|i| conn.in_flight.remove(i));
        if let Some(request) = answered.filter(|r| ok && r.method == wire::INITIALIZE) {
            self.handshake = Handshake::Legacy { initialize: request.message, version: protocol_version };
        }
        self.emit(&ended(&line))?;
        self.mark_working();
        Ok(())
    }

    fn on_server_end(&mut self, now: Duration, conn_id: u64, partial: usize) -> Step {
        if self.conn.as_ref().is_some_and(|c| c.id == conn_id) {
            self.lose_connection(now, partial)
        } else {
            Ok(())
        }
    }

    // ----- small helpers -----

    fn is_live(&self) -> bool {
        self.conn.as_ref().is_some_and(|c| matches!(c.phase, Phase::Live))
    }

    fn legacy_version(&self) -> Option<String> {
        match &self.handshake {
            Handshake::Legacy { version, .. } => version.clone(),
            Handshake::Stateless => None,
        }
    }

    /// One whole line to stdout (I4). A failed stdout ends the relay.
    fn emit(&mut self, line: &[u8]) -> Step {
        match self.stdout.write_all(line).and_then(|()| self.stdout.flush()) {
            Ok(()) => Ok(()),
            Err(e) => {
                self.note(&format!("orcastudio --mcp: relay failed: {e}"));
                Err(RelayEnd::Failed)
            }
        }
    }

    /// One stderr line (a diagnostic; never stdout).
    fn note(&mut self, line: &str) {
        let _ = writeln!(self.stderr, "{line}");
    }
}

/// `line` with its `\n`.
fn ended(line: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(line.len() + 1);
    bytes.extend_from_slice(line);
    bytes.push(b'\n');
    bytes
}

/// Read `from` until EOF or an error, handing each complete line (without its `\n`) to `each` until
/// it returns false. Returns the bytes of an unended last line, and how reading ended.
fn read_lines(mut from: impl Read, mut each: impl FnMut(Vec<u8>) -> bool) -> (usize, io::Result<()>) {
    let mut lines = LineSplitter::default();
    let mut buf = [0u8; 8192];
    loop {
        let n = match from.read(&mut buf) {
            Ok(0) => return (lines.partial_len(), Ok(())),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return (lines.partial_len(), Err(e)),
        };
        for line in lines.push(&buf[..n]) {
            if !each(line) {
                return (0, Ok(()));
            }
        }
    }
}
