//! A small RFC 4180 reader (ADR-021 B12 amendment, items 2 and 10). The seed import reads a study's
//! `INDEX.csv` with it, and the SI export's post-condition parses its own `INDEX.csv` back with the
//! same reader, so a field the writer quotes wrongly fails the round-trip instead of passing it.
//!
//! The grammar, strictly:
//! - a record ends at CRLF (RFC 4180) or a bare LF (what most tools write); the last record's line
//!   break is optional, and a break at the very end of the text opens no further record;
//! - fields are separated by `,`; a field is either **quoted** — it starts with `"`, any character
//!   (`,`, CR, LF) may sit inside, `""` stands for one `"`, and the closing `"` is followed by `,`, a
//!   line break or the end — or **unquoted**, holding no `"` and no CR;
//! - anything else is an error naming the line: a `"` inside an unquoted field, text after a closing
//!   quote, a quote never closed, a CR not followed by LF outside quotes.
//!
//! Fields come back exactly as written (unquoted, `""` undone, nothing trimmed): trimming is the
//! caller's rule (the seed trims ASCII whitespace, item 2; the round-trip compares exactly). A byte-
//! order mark is the caller's too ([`strip_bom`]).

/// One record: the line it starts on (1-based) and its fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub line: usize,
    pub fields: Vec<String>,
}

/// Why the text is not RFC 4180, and on which line (1-based).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("line {line}: {problem}")]
pub struct CsvError {
    pub line: usize,
    pub problem: &'static str,
}

/// `text` without one leading UTF-8 byte-order mark (U+FEFF), if it has one.
pub fn strip_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

/// Every record of `text`, in order. An empty text has no records.
pub fn parse_records(text: &str) -> Result<Vec<Record>, CsvError> {
    let mut records = Vec::new();
    let mut chars = text.chars().peekable();
    let mut line = 1;
    while chars.peek().is_some() {
        let start_line = line;
        let mut fields = Vec::new();
        loop {
            let mut field = String::new();
            if chars.peek() == Some(&'"') {
                chars.next();
                loop {
                    match chars.next() {
                        None => return Err(CsvError { line: start_line, problem: "a quoted field is never closed" }),
                        Some('"') if chars.peek() == Some(&'"') => {
                            chars.next();
                            field.push('"');
                        }
                        Some('"') => break,
                        Some(c) => {
                            if c == '\n' {
                                line += 1;
                            }
                            field.push(c);
                        }
                    }
                }
                if !matches!(chars.peek(), None | Some(',') | Some('\r') | Some('\n')) {
                    return Err(CsvError { line, problem: "text follows a closing quote" });
                }
            } else {
                while let Some(&c) = chars.peek() {
                    match c {
                        ',' | '\r' | '\n' => break,
                        '"' => return Err(CsvError { line, problem: "a quote inside an unquoted field" }),
                        _ => {
                            field.push(c);
                            chars.next();
                        }
                    }
                }
            }
            fields.push(field);
            // Both branches above stop only at a comma, a line break or the end.
            match chars.next() {
                Some('\r') => {
                    if chars.next() != Some('\n') {
                        return Err(CsvError { line, problem: "a CR not followed by LF" });
                    }
                    line += 1;
                    break;
                }
                Some('\n') => {
                    line += 1;
                    break;
                }
                None => break,
                _ => {} // the comma: the next field follows
            }
        }
        records.push(Record { line: start_line, fields });
    }
    Ok(records)
}

/// Whether every record of `text` ends in CRLF — the strict RFC 4180 line end, which [`parse_records`]
/// does not insist on (it also takes a bare LF). The SI export's `INDEX.csv` post-condition asks this
/// on top of the parse (ADR-021 B12 amendment, item 10). A line break inside a quoted field is field
/// content and is not checked; a non-empty text must end with CRLF.
pub fn records_end_in_crlf(text: &str) -> Result<(), CsvError> {
    let mut quoted = false;
    let mut previous = None;
    let mut line = 1;
    for c in text.chars() {
        match c {
            '"' => quoted = !quoted,
            '\n' if !quoted && previous != Some('\r') => return Err(CsvError { line, problem: "a record ends in a bare LF, not CRLF" }),
            _ => {}
        }
        if c == '\n' {
            line += 1;
        }
        previous = Some(c);
    }
    if !text.is_empty() && !text.ends_with("\r\n") {
        return Err(CsvError { line, problem: "the last record does not end in CRLF" });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(text: &str) -> Vec<Vec<String>> {
        parse_records(text).unwrap().into_iter().map(|r| r.fields).collect()
    }

    #[test]
    fn plain_records_with_crlf_lf_and_no_final_break() {
        assert_eq!(fields("a,b\r\nc,d\r\n"), [["a", "b"], ["c", "d"]]);
        assert_eq!(fields("a,b\nc,d"), [["a", "b"], ["c", "d"]]);
        assert_eq!(fields(""), Vec::<Vec<String>>::new());
        assert_eq!(fields("a,,\r\n"), [["a", "", ""]], "empty fields are kept");
    }

    #[test]
    fn quoted_fields_hold_commas_quotes_and_line_breaks() {
        assert_eq!(fields("\"E1, GOAT\",x\r\n"), [["E1, GOAT", "x"]]);
        assert_eq!(fields("\"say \"\"hi\"\"\",x\r\n"), [["say \"hi\"", "x"]]);
        assert_eq!(fields("\"two\r\nlines\",x\r\nnext,y\r\n"), [["two\r\nlines", "x"], ["next", "y"]]);
        assert_eq!(fields("\"\",x"), [["", "x"]]);
        let records = parse_records("h\r\n\"a\nb\"\r\nc\r\n").unwrap();
        assert_eq!(records.iter().map(|r| r.line).collect::<Vec<_>>(), [1, 2, 4], "a record's line is where it starts");
    }

    #[test]
    fn fields_are_not_trimmed_and_a_blank_line_is_one_empty_field() {
        assert_eq!(fields(" a , b \r\n"), [[" a ", " b "]]);
        assert_eq!(fields("a\r\n\r\nb\r\n"), [vec!["a"], vec![""], vec!["b"]]);
    }

    #[test]
    fn malformed_text_is_an_error_naming_the_line() {
        let err = |text: &str| parse_records(text).unwrap_err();
        assert_eq!(err("a,b\r\nc,\"open\r\n"), CsvError { line: 2, problem: "a quoted field is never closed" });
        assert_eq!(err("a,\"q\"x\r\n"), CsvError { line: 1, problem: "text follows a closing quote" });
        assert_eq!(err("ok\r\na\"b\r\n"), CsvError { line: 2, problem: "a quote inside an unquoted field" });
        assert_eq!(err("a\rb\r\n"), CsvError { line: 1, problem: "a CR not followed by LF" });
        assert_eq!(err("a, \"b\"\r\n").problem, "a quote inside an unquoted field", "a space before a quote is not RFC 4180");
    }

    #[test]
    fn crlf_is_required_outside_quotes_only() {
        assert_eq!(records_end_in_crlf("a,b\r\nc,d\r\n"), Ok(()));
        assert_eq!(records_end_in_crlf("\"two\nlines\",x\r\n"), Ok(()), "a quoted line break is content");
        assert_eq!(records_end_in_crlf(""), Ok(()));
        assert_eq!(records_end_in_crlf("a\r\nb\nc\r\n"), Err(CsvError { line: 2, problem: "a record ends in a bare LF, not CRLF" }));
        assert_eq!(records_end_in_crlf("a\r\nb"), Err(CsvError { line: 2, problem: "the last record does not end in CRLF" }));
    }

    #[test]
    fn a_bom_is_stripped_once() {
        assert_eq!(strip_bom("\u{feff}code,job_id"), "code,job_id");
        assert_eq!(strip_bom("code"), "code");
        assert_eq!(strip_bom("\u{feff}\u{feff}x"), "\u{feff}x");
    }
}
