use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

fn write_message(input: &mut impl Write, value: &Value) {
    let body = serde_json::to_vec(value).expect("serialize LSP message");
    write!(input, "Content-Length: {}\r\n\r\n", body.len()).expect("write LSP header");
    input.write_all(&body).expect("write LSP body");
    input.flush().expect("flush LSP message");
}

fn read_message(output: &mut impl BufRead) -> Value {
    let mut length = None;
    loop {
        let mut line = String::new();
        output.read_line(&mut line).expect("read LSP header");
        assert!(!line.is_empty(), "server closed before a complete header");
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            break;
        }
        if let Some(value) = line.strip_prefix("Content-Length: ") {
            length = Some(value.parse::<usize>().expect("content length"));
        }
    }
    let length = length.expect("Content-Length header");
    let mut body = vec![0; length];
    output.read_exact(&mut body).expect("read LSP body");
    serde_json::from_slice(&body).expect("decode LSP message")
}

#[test]
fn lsp_subcommand_speaks_standard_stdio_framing() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_scatto"))
        .arg("lsp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start scatto lsp");
    let mut input = child.stdin.take().expect("child stdin");
    let stdout = child.stdout.take().expect("child stdout");
    let mut output = BufReader::new(stdout);

    write_message(
        &mut input,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "processId": null,
                "capabilities": {},
            },
        }),
    );
    let initialize = read_message(&mut output);
    assert_eq!(initialize["id"], 1);
    assert_eq!(initialize["result"]["capabilities"]["hoverProvider"], true);
    assert_eq!(
        initialize["result"]["capabilities"]["definitionProvider"],
        true
    );

    write_message(
        &mut input,
        &json!({
            "jsonrpc": "2.0",
            "method": "initialized",
            "params": {},
        }),
    );
    write_message(
        &mut input,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "shutdown",
        }),
    );
    let shutdown = read_message(&mut output);
    assert_eq!(shutdown["id"], 2);
    assert!(shutdown.get("error").is_none());

    write_message(
        &mut input,
        &json!({
            "jsonrpc": "2.0",
            "method": "exit",
        }),
    );
    drop(input);
    let status = child.wait().expect("wait for scatto lsp");
    assert!(status.success(), "{status}");
    let mut stderr = String::new();
    child
        .stderr
        .take()
        .expect("child stderr")
        .read_to_string(&mut stderr)
        .expect("read child stderr");
    assert!(stderr.is_empty(), "{stderr}");
}
