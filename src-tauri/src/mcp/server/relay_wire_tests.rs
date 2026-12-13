//! What the relay reads in a line and the lines it writes (ADR-027 B13 amendment, items 1, 3, 4).
//! The comparison with the server's real `BUSY` reply is `server_tests::the_relays_tool_error_*`.

use serde_json::{json, Value};

use super::relay_wire::*;

fn parse(line: &[u8]) -> Value {
    assert_eq!(line.last(), Some(&b'\n'), "one whole line: {}", String::from_utf8_lossy(line));
    assert_eq!(line.iter().filter(|b| **b == b'\n').count(), 1, "exactly one line");
    serde_json::from_slice(line).unwrap()
}

fn request(line: &str) -> Request {
    match read_client(line.as_bytes()) {
        ClientLine::Request(r) => r,
        other => panic!("not a request: {other:?}"),
    }
}

/// Item 1: the id is kept as the exact JSON value. NEGATIVE CONTROL (`ctl:id_exact`): key ids by
/// their text (`1` and `"1"` both `1`) → red.
#[test]
fn one_and_the_string_one_are_different_ids() {
    let number = request(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#);
    let string = request(r#"{"jsonrpc":"2.0","id":"1","method":"ping"}"#);
    assert_ne!(number.key, string.key, "[ctl:id_exact]");
    assert_eq!(number.id, json!(1));
    assert_eq!(string.id, json!("1"));
    let ServerLine::Response { key, ok, .. } = read_server(br#"{"jsonrpc":"2.0","id":"1","result":{}}"#) else { panic!() };
    assert!(ok);
    assert_eq!(key, string.key, "[ctl:id_exact] a reply to \"1\" is tracked under \"1\"");
    assert_ne!(key, number.key, "[ctl:id_exact]");
}

#[test]
fn a_client_line_is_a_request_a_notification_a_response_or_invalid() {
    let r = request(r#"{"jsonrpc":"2.0","id":"server-discover-probe-1","method":"server/discover","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28"}}}"#);
    assert_eq!((r.method.as_str(), r.meta_version.as_deref()), (DISCOVER, Some("2026-07-28")));
    assert_eq!(r.line, br#"{"jsonrpc":"2.0","id":"server-discover-probe-1","method":"server/discover","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28"}}}"#.to_vec());
    assert_eq!(request(r#"{"jsonrpc":"2.0","id":0,"method":"tools/list"}"#).meta_version, None);

    assert_eq!(
        read_client(br#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":3}}"#),
        ClientLine::Notification { method: CANCELLED.into(), cancels: Some(json!(3)) }
    );
    assert_eq!(
        read_client(br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#),
        ClientLine::Notification { method: INITIALIZED.into(), cancels: None }
    );
    assert_eq!(read_client(br#"{"jsonrpc":"2.0","id":4,"result":{}}"#), ClientLine::Response);
    assert_eq!(read_client(b"not json"), ClientLine::Invalid(PARSE_ERROR));
    assert_eq!(read_client(br#"[{"jsonrpc":"2.0","id":1,"method":"ping"}]"#), ClientLine::Invalid(INVALID_REQUEST), "a batch");
    assert_eq!(read_client(b"7"), ClientLine::Invalid(INVALID_REQUEST));
    assert_eq!(read_client(b"{}"), ClientLine::Invalid(INVALID_REQUEST));
    assert_eq!(read_client(br#"{"jsonrpc":"2.0","id":{"a":1},"method":"ping"}"#), ClientLine::Invalid(INVALID_REQUEST));
}

#[test]
fn a_server_line_is_a_response_or_anything_else() {
    assert_eq!(
        read_server(br#"{"jsonrpc":"2.0","id":0,"result":{"protocolVersion":"2025-06-18"}}"#),
        ServerLine::Response { key: "0".into(), ok: true, protocol_version: Some("2025-06-18".into()) }
    );
    assert_eq!(
        read_server(br#"{"jsonrpc":"2.0","id":2,"error":{"code":-32601,"message":"x"}}"#),
        ServerLine::Response { key: "2".into(), ok: false, protocol_version: None }
    );
    assert_eq!(read_server(b"garbage"), ServerLine::Other);
    assert_eq!(read_server(br#"{"jsonrpc":"2.0","method":"notifications/message"}"#), ServerLine::Other);
    // L1: a malformed reply still answers its id (neither, or both, of `result` / `error`): not ok.
    // NEGATIVE CONTROL (`ctl:malformed_reply`): treat it as `Other` → red here and in `relay_tests`.
    assert_eq!(read_server(br#"{"jsonrpc":"2.0","id":2}"#), ServerLine::Response { key: "2".into(), ok: false, protocol_version: None }, "[ctl:malformed_reply]");
    assert_eq!(
        read_server(br#"{"jsonrpc":"2.0","id":3,"result":{},"error":{"code":1,"message":"x"}}"#),
        ServerLine::Response { key: "3".into(), ok: false, protocol_version: None },
        "[ctl:malformed_reply]"
    );
    assert_eq!(read_server(br#"{"jsonrpc":"2.0","result":{}}"#), ServerLine::Other, "no id: answers nothing");
}

/// Item 3: `resultType` for 2026-07-28 and later, absent before (and with no version at all).
/// NEGATIVE CONTROL (`ctl:result_type`): `carries_result_type` always true → red.
#[test]
fn the_tool_error_carries_result_type_from_2026_07_28_only() {
    let new = parse(&tool_error_line(&json!(5), "t", Some("2026-07-28")));
    assert_eq!(new, json!({"jsonrpc":"2.0","id":5,"result":{"resultType":"complete","content":[{"type":"text","text":"t"}],"isError":true}}));
    for old in [Some("2025-06-18"), Some("2025-11-25"), None] {
        let legacy = parse(&tool_error_line(&json!("a"), "t", old));
        assert_eq!(legacy, json!({"jsonrpc":"2.0","id":"a","result":{"content":[{"type":"text","text":"t"}],"isError":true}}), "[ctl:result_type] {old:?}");
    }
}

#[test]
fn the_answer_is_a_tool_result_for_tools_call_and_a_json_rpc_error_otherwise() {
    let call = request(r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"get_job"}}"#);
    let answered = parse(&answer(&call, "why", Some("2025-06-18")));
    assert_eq!(answered["result"]["isError"], json!(true));
    assert_eq!(answered["result"]["content"][0]["text"], json!("why"));
    assert!(answered["result"].get("resultType").is_none(), "the legacy version applies when the request has none");

    let ping = request(r#"{"jsonrpc":"2.0","id":"p","method":"ping"}"#);
    assert_eq!(parse(&answer(&ping, "why", None)), json!({"jsonrpc":"2.0","id":"p","error":{"code":RELAY_ERROR,"message":"why"}}));
    assert_eq!(parse(&invalid_line(PARSE_ERROR))["id"], Value::Null);
    assert_eq!(parse(&invalid_line(PARSE_ERROR))["error"]["code"], json!(-32700));
    assert_eq!(parse(&invalid_line(INVALID_REQUEST))["error"]["code"], json!(-32600));
}

#[test]
fn with_id_replaces_only_the_id() {
    let discover = request(r#"{"jsonrpc":"2.0","id":"server-discover-probe-1","method":"server/discover","params":{"x":1}}"#);
    let replayed = parse(&with_id(&discover.message, &json!("relay-replay-3")));
    assert_eq!(replayed, json!({"jsonrpc":"2.0","id":"relay-replay-3","method":"server/discover","params":{"x":1}}));
}

/// Item 1 framing. NEGATIVE CONTROL (`ctl:splitter`): end a line at every chunk end → red.
#[test]
fn the_splitter_keeps_a_partial_line_until_its_end_arrives() {
    let mut s = LineSplitter::default();
    assert_eq!(s.push(b"{\"a\":1}\n{\"b\""), vec![b"{\"a\":1}".to_vec()], "[ctl:splitter]");
    assert_eq!(s.partial_len(), 4);
    assert_eq!(s.push(b":2}\n\n{\"c\":3}"), vec![b"{\"b\":2}".to_vec(), Vec::new()], "[ctl:splitter]");
    assert_eq!(s.partial_len(), 7);
    assert_eq!(s.push(b"\n"), vec![b"{\"c\":3}".to_vec()]);
    assert_eq!(s.partial_len(), 0);
}
