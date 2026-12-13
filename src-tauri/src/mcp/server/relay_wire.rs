//! What the relay reads in a line, and the lines it writes itself (ADR-027 B13 amendment, items 1, 3,
//! 4 and 6). Pure: no I/O, no clock.
//!
//! - **Framing.** Both directions are newline-delimited JSON-RPC (measured,
//!   `wiki/architecture/mcp-relay-reconnect-probe.md`). [`LineSplitter`] cuts a byte stream on `\n`
//!   and keeps a partial trailing line until the rest arrives.
//! - **Reading a line.** A line is parsed only to learn its `id` (kept as the exact JSON value: `1`
//!   and `"1"` are different ids, so [`id_key`] is the compact JSON text), its `method`, and whether
//!   it is a request (`id` + `method`), a notification (`method`, no `id`) or a response.
//! - **Writing a line.** The relay's own responses: a **tool error result** for a `tools/call`, built
//!   as the server builds `BUSY` (`service.rs`, `CallToolResult::error`), with `"resultType"` kept
//!   for protocol `2026-07-28` and later and stripped for older peers by the same `rmcp` calls the
//!   server's handler makes (`rmcp` 3.11.0 `handler/server.rs:308-323`); a JSON-RPC error (`-32000`)
//!   for any other method; `-32700` / `-32600` with a null id for a line that is not a request.

use rmcp::model::{CallToolResult, ContentBlock, ServerResult};
use serde_json::{json, Value};

pub const INITIALIZE: &str = "initialize";
pub const INITIALIZED: &str = "notifications/initialized";
pub const DISCOVER: &str = "server/discover";
pub const CANCELLED: &str = "notifications/cancelled";
pub const TOOLS_CALL: &str = "tools/call";

/// Where a stateless request carries its protocol version (`params._meta`).
pub const META_PROTOCOL_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
/// The first protocol version whose results carry `"resultType"`. ISO dates compare lexically the
/// same as chronologically, as `rmcp` compares them.
pub const RESULT_TYPE_SINCE: &str = "2026-07-28";

/// JSON-RPC: the line is not JSON.
pub const PARSE_ERROR: i64 = -32700;
/// JSON-RPC: JSON, but not one request object (a batch, a bare value, an object with neither
/// `method` nor a response's fields).
pub const INVALID_REQUEST: i64 = -32600;
/// JSON-RPC server error: the relay's answer to a non-`tools/call` request it could not deliver.
pub const RELAY_ERROR: i64 = -32000;

/// A request, as the relay keeps it.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    /// The client's id, exactly as sent.
    pub id: Value,
    /// [`id_key`] of `id`.
    pub key: String,
    pub method: String,
    /// `params._meta[META_PROTOCOL_VERSION]`, when it is a string.
    pub meta_version: Option<String>,
    /// The parsed message (a kept `initialize` or `server/discover` is replayed from it).
    pub message: Value,
    /// The line exactly as received, without its `\n`.
    pub line: Vec<u8>,
}

/// A client line, read as far as the relay needs.
#[derive(Debug, Clone, PartialEq)]
pub enum ClientLine {
    Request(Request),
    /// `cancels` is a `notifications/cancelled`' `params.requestId`.
    Notification { method: String, cancels: Option<Value> },
    /// A response from the client (the server never asks it anything — measured — but it is
    /// carried like any other line).
    Response,
    /// Not a request, a notification or a response: the code the relay answers it with
    /// ([`PARSE_ERROR`] or [`INVALID_REQUEST`]) when it cannot be forwarded.
    Invalid(i64),
}

/// A server line, read as far as the relay needs.
#[derive(Debug, Clone, PartialEq)]
pub enum ServerLine {
    /// An id and no method: `ok` is `result` without `error` (a malformed reply is not ok);
    /// `protocol_version` is `result.protocolVersion` (an `initialize` reply's agreed version).
    Response { key: String, ok: bool, protocol_version: Option<String> },
    /// Anything else: forwarded as is.
    Other,
}

/// The key an id is tracked under: its compact JSON text, so `1` and `"1"` differ.
pub fn id_key(id: &Value) -> String {
    id.to_string()
}

/// Read one client line (without its `\n`).
pub fn read_client(line: &[u8]) -> ClientLine {
    let Ok(message) = serde_json::from_slice::<Value>(line) else { return ClientLine::Invalid(PARSE_ERROR) };
    let Some(object) = message.as_object() else { return ClientLine::Invalid(INVALID_REQUEST) };
    match (object.get("method").and_then(Value::as_str), object.get("id")) {
        (Some(method), Some(id)) if id.is_string() || id.is_number() => {
            let meta_version = message
                .pointer("/params/_meta")
                .and_then(|meta| meta.get(META_PROTOCOL_VERSION))
                .and_then(Value::as_str)
                .map(str::to_string);
            ClientLine::Request(Request {
                id: id.clone(),
                key: id_key(id),
                method: method.to_string(),
                meta_version,
                line: line.to_vec(),
                message: message.clone(),
            })
        }
        (Some(_), Some(_)) => ClientLine::Invalid(INVALID_REQUEST),
        (Some(method), None) => ClientLine::Notification {
            method: method.to_string(),
            cancels: (method == CANCELLED).then(|| message.pointer("/params/requestId").cloned()).flatten(),
        },
        (None, Some(_)) if object.contains_key("result") || object.contains_key("error") => ClientLine::Response,
        (None, _) => ClientLine::Invalid(INVALID_REQUEST),
    }
}

/// Read one server line (without its `\n`).
pub fn read_server(line: &[u8]) -> ServerLine {
    let Ok(message) = serde_json::from_slice::<Value>(line) else { return ServerLine::Other };
    let Some(object) = message.as_object() else { return ServerLine::Other };
    if object.contains_key("method") {
        return ServerLine::Other;
    }
    // Any line with an id and no method answers that id, a malformed one (both or neither of
    // `result` / `error`) included: forwarding it ends the id's tracking, so a later loss cannot
    // answer it again (I1). Only `result` without `error` is a success.
    let Some(id) = object.get("id") else { return ServerLine::Other };
    let ok = object.contains_key("result") && !object.contains_key("error");
    let protocol_version = message.pointer("/result/protocolVersion").and_then(Value::as_str).map(str::to_string);
    ServerLine::Response { key: id_key(id), ok, protocol_version }
}

/// Whether a result for `protocol_version` carries `"resultType"` (absent version: an older peer).
pub fn carries_result_type(protocol_version: Option<&str>) -> bool {
    protocol_version.is_some_and(|v| v >= RESULT_TYPE_SINCE)
}

/// A tool error result with `text`, for the request `id`, shaped for `protocol_version` as `rmcp`
/// shapes the server's own `BUSY`. One line, with its `\n`.
pub fn tool_error_line(id: &Value, text: &str, protocol_version: Option<&str>) -> Vec<u8> {
    let mut result = ServerResult::CallToolResult(CallToolResult::error(vec![ContentBlock::text(text)]));
    if carries_result_type(protocol_version) {
        result.fill_missing_cache_hints();
    } else {
        result.strip_result_type_for_legacy_peer();
        result.strip_non_object_output_for_legacy_peer();
    }
    let ServerResult::CallToolResult(result) = result else { return rpc_error_line(id, RELAY_ERROR, text) };
    match serde_json::to_value(&result) {
        Ok(result) => line(json!({ "jsonrpc": "2.0", "id": id, "result": result })),
        // Not reachable for a text block; the client still gets exactly one answer, with the text.
        Err(_) => rpc_error_line(id, RELAY_ERROR, text),
    }
}

/// A JSON-RPC error for `id`. One line, with its `\n`.
pub fn rpc_error_line(id: &Value, code: i64, text: &str) -> Vec<u8> {
    line(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": text } }))
}

/// The relay's answer to `request` with `text`: a tool error result for a `tools/call` (so the model
/// reads it), a [`RELAY_ERROR`] otherwise. `legacy_version` is the version agreed at `initialize`,
/// used when the request carries none of its own.
pub fn answer(request: &Request, text: &str, legacy_version: Option<&str>) -> Vec<u8> {
    if request.method == TOOLS_CALL {
        tool_error_line(&request.id, text, request.meta_version.as_deref().or(legacy_version))
    } else {
        rpc_error_line(&request.id, RELAY_ERROR, text)
    }
}

/// The relay's local answer to a client line that is not a request: `code`, id null.
pub fn invalid_line(code: i64) -> Vec<u8> {
    let text = if code == PARSE_ERROR { "Parse error" } else { "Invalid Request" };
    rpc_error_line(&Value::Null, code, text)
}

/// `message` with its id replaced by `id`. One line, with its `\n`.
pub fn with_id(message: &Value, id: &Value) -> Vec<u8> {
    let mut message = message.clone();
    message["id"] = id.clone();
    line(message)
}

fn line(message: Value) -> Vec<u8> {
    let mut bytes = message.to_string().into_bytes();
    bytes.push(b'\n');
    bytes
}

/// Cuts a byte stream into lines on `\n`. A partial trailing line waits for the rest.
#[derive(Debug, Default)]
pub struct LineSplitter {
    partial: Vec<u8>,
}

impl LineSplitter {
    /// Append `bytes`; return every line they complete, each without its `\n`.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Vec<u8>> {
        let mut lines = Vec::new();
        for piece in bytes.split_inclusive(|b| *b == b'\n') {
            match piece.strip_suffix(b"\n") {
                Some(end) => {
                    self.partial.extend_from_slice(end);
                    lines.push(std::mem::take(&mut self.partial));
                }
                None => self.partial.extend_from_slice(piece),
            }
        }
        lines
    }

    /// The bytes of a line not yet ended.
    pub fn partial_len(&self) -> usize {
        self.partial.len()
    }
}
