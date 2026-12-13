# MCP relay reconnect — what a real client and our server do (rule #10 record under ADR-027 B13)

Measured 2026-12-13 by a prober at `278ae4d` against Anton's running `tauri dev` (socket
`$XDG_RUNTIME_DIR/orcastudio/mcp.sock`). Only read calls were made (`tools/list`, `list_jobs` limit 1, `ping`). Serves the
ADR-027 B13 amendment (the relay reconnects after an app restart). Companion of
[mcp-transport-probe.md](mcp-transport-probe.md) (M0).

## The client (Claude Code 2.1.318)

Method: a tee wrapper around `orcastudio --mcp` (the command in the research project's `.mcp.json`), driven by
`claude -p --mcp-config <tmp> --strict-mcp-config`. The CLI was not logged in, so no model turn ran; the MCP handshake
runs before that failure, so the handshake traffic is real client output. **A real `tools/call` from the client was not
observed.**

| Fact | Evidence |
|---|---|
| Framing: newline-delimited JSON-RPC, one compact object per line, UTF-8; no Content-Length, no batches. | every line in both directions ended in `\n`, none embedded one |
| Against our server the client's first message is **`server/discover`** (protocol `2026-07-28`), id `"server-discover-probe-1"`; every later request carries the full `_meta` (protocolVersion, clientInfo, clientCapabilities). **No `initialize`, no `notifications/initialized`** — the client works statelessly. | wire log: `server/discover`, then `tools/list` id 0 with `_meta`; `grep -c initialize` = 0 |
| Our server answers `server/discover` with `supportedVersions` `2024-11-05` … `2026-07-28`, `capabilities: {tools: {}}`, the instructions, `ttlMs: 0`. | wire log, 23 ms |
| Legacy fallback (only when the server rejects `server/discover`, shown with a fake server answering `-32601`): `initialize` id 0 (protocolVersion `2025-11-25`), `notifications/initialized`, then `tools/list` id 1. | wire log of the fallback run |
| After `server/discover` ids are integers from 0. | wire log |
| The server never sends a request or notification to the client. | no unsolicited line in any run; no notify/peer call in `src-tauri/src/mcp/server/*.rs` |
| A stdio server that hard-closes during the probe is respawned by the client in legacy mode; a pre-init exit is reported as `Connection failed … (CONNECTION_CLOSED)`. | client `--debug mcp` log |
| What the client does when the relay exits mid-session is M0's measured behaviour ([mcp-transport-probe.md](mcp-transport-probe.md) §5: a lazy re-launch on the next call; no retry for ≥ 44 s if the app is still down). Not measured here: whether a re-launched **stateless** client sends `server/discover` again, and whether it sends `ping` / `notifications/cancelled` over a long session. | M0 §5; this probe had no model turn |

## The server (rmcp over the Unix socket), direct connections

| Fact | Evidence |
|---|---|
| A fresh second connection accepts `initialize` + `notifications/initialized` + `tools/list` and answers identically (the `initialize` reply byte-identical, `tools/list` sha256 equal). | two direct connections |
| `initialize` twice on one connection is accepted (second gets a normal result with its own id); a string id and an older `protocolVersion` are accepted; `notifications/initialized` is not required before `tools/list`. | direct requests |
| A stateless request with `_meta` works on a fresh connection with no `server/discover` and no `initialize` — **a bare reconnect suffices for a stateless client**. | `tools/call list_jobs` with `_meta` on a fresh connection |
| A non-initialize request without `_meta` before `initialize` gets `-32602` (the connection stays open). | direct request |
| **A notification as the first message on a fresh connection closes the connection** (`notifications/initialized`, `…/cancelled`, `…/roots/list_changed` all: immediate EOF). A notification mid-session is fine. | direct connections K1–K3 |
| A batch array → `-32600`; a pretty-printed message → `-32600` per line; Content-Length framing → no reply. | direct requests |
| Connecting to a missing socket → `ENOENT`; to a stale socket file → `ECONNREFUSED`. | scratch path |

## Code facts (not run)

- Per-connection state (`service.rs:99-125` `ConnState`): the `closed` flag, 4 request permits, the read counts — all
  fresh on a new connection. At most 4 connections; a slot frees after the old connection's drain (`listener.rs:7-9`).
- A `create_job` runs as a detached tracked task that survives a hang-up (`create_job_task.rs:12-14`): its outcome is
  unknown to a client whose connection dropped.
- The restart gap: setup's first lifecycle step binds the socket at once (`lib.rs:105`, `tick.rs:11`,
  `lifecycle.rs:166-176`, `:446-509`); if that step fails (the old instance's lock, a busy DB) the next is 30 s later —
  realistic bound ≈ 30 s + the app's start-up (`tauri dev` recompiles are unbounded). A clean exit unlinks the socket
  (ENOENT); a crash leaves a stale file (ECONNREFUSED) that `bind` removes.
