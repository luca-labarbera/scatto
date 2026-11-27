use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use lsp_server::{Connection, Message, Notification, Request, RequestId};
use lsp_types::{
    DidChangeTextDocumentParams, DidCloseTextDocumentParams, DidOpenTextDocumentParams, Position,
    Range, TextDocumentContentChangeEvent, TextDocumentIdentifier, TextDocumentItem,
    VersionedTextDocumentIdentifier,
};
use serde_json::{Value, json};

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

fn temporary_project() -> (PathBuf, PathBuf) {
    let unique = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
    let parent =
        std::env::temp_dir().join(format!("scatto-lsp-test-{}-{unique}", std::process::id()));
    fs::create_dir_all(&parent).expect("create test parent");
    let root = scatto_build::create_project(&parent, "demo").expect("create project");
    let root = fs::canonicalize(root).expect("canonicalize project root");
    (parent, root)
}

fn uri(path: &Path) -> String {
    format!("file://{}", path.display())
}

fn send(client: &Connection, message: Message) {
    client.sender.send(message).expect("send client message");
}

fn receive(client: &Connection) -> Message {
    client
        .receiver
        .recv_timeout(Duration::from_secs(5))
        .expect("receive server message")
}

fn request(id: &str, method: &str, params: Value) -> Request {
    Request::new(RequestId::from(id.to_owned()), method.to_owned(), params)
}

fn notification(method: &str, params: Value) -> Notification {
    Notification::new(method.to_owned(), params)
}

fn ok_result(response: lsp_server::Response) -> Value {
    response.response_result.expect("successful response")
}

fn error_code(response: lsp_server::Response) -> i32 {
    response.response_result.expect_err("error response").code
}

#[test]
fn lsp_serves_incremental_diagnostics_and_navigation() {
    let (parent, root) = temporary_project();
    let (server, client) = Connection::memory();
    let server_thread = thread::spawn(move || scatto_lsp::run_connection(server));
    let source_uri = uri(&root.join("src/main.scatto"));
    let root_uri = uri(&root);

    send(
        &client,
        Message::Request(request(
            "initialize",
            "initialize",
            json!({
                "processId": null,
                "rootUri": root_uri,
                "capabilities": {},
            }),
        )),
    );
    let Message::Response(initialize) = receive(&client) else {
        panic!("expected initialize response");
    };
    let initialize = ok_result(initialize);
    let capabilities = &initialize["capabilities"];
    assert_eq!(capabilities["hoverProvider"], true);
    assert_eq!(capabilities["definitionProvider"], true);

    send(
        &client,
        Message::Notification(notification("initialized", json!({}))),
    );
    let Message::Notification(initial_diagnostics) = receive(&client) else {
        panic!("expected initial diagnostics");
    };
    assert_eq!(
        initial_diagnostics.method,
        "textDocument/publishDiagnostics"
    );
    assert_eq!(initial_diagnostics.params["diagnostics"], json!([]));

    let text = "fn main() -> Unit {\n    let value: Int = 42\n    let _copy = value\n}\n";
    send(
        &client,
        Message::Notification(notification(
            "textDocument/didOpen",
            serde_json::to_value(DidOpenTextDocumentParams {
                text_document: TextDocumentItem {
                    uri: source_uri.parse().expect("source URI"),
                    language_id: "scatto".to_owned(),
                    version: 1,
                    text: text.to_owned(),
                },
            })
            .expect("open params"),
        )),
    );
    let Message::Notification(opened_diagnostics) = receive(&client) else {
        panic!("expected opened diagnostics");
    };
    assert_eq!(
        opened_diagnostics.method, "textDocument/publishDiagnostics",
        "{:?}",
        opened_diagnostics.params
    );
    assert_eq!(opened_diagnostics.params["diagnostics"], json!([]));

    send(
        &client,
        Message::Request(request(
            "hover",
            "textDocument/hover",
            json!({
                "textDocument": {"uri": source_uri},
                "position": {"line": 2, "character": 18},
            }),
        )),
    );
    let Message::Response(hover) = receive(&client) else {
        panic!("expected hover response");
    };
    let hover = ok_result(hover);
    assert!(
        hover["contents"]["value"]
            .as_str()
            .is_some_and(|value| value.contains("let value: I64")),
        "{hover}"
    );

    send(
        &client,
        Message::Request(request(
            "definition",
            "textDocument/definition",
            json!({
                "textDocument": {"uri": source_uri},
                "position": {"line": 2, "character": 18},
            }),
        )),
    );
    let Message::Response(definition) = receive(&client) else {
        panic!("expected definition response");
    };
    let definition = ok_result(definition);
    assert_eq!(definition["uri"], source_uri);
    assert_eq!(definition["range"]["start"]["line"], 1);
    assert_eq!(definition["range"]["start"]["character"], 8);

    send(
        &client,
        Message::Notification(notification(
            "textDocument/didChange",
            serde_json::to_value(DidChangeTextDocumentParams {
                text_document: VersionedTextDocumentIdentifier {
                    uri: source_uri.parse().expect("source URI"),
                    version: 2,
                },
                content_changes: vec![TextDocumentContentChangeEvent {
                    range: Some(Range {
                        start: Position {
                            line: 1,
                            character: 21,
                        },
                        end: Position {
                            line: 1,
                            character: 23,
                        },
                    }),
                    range_length: Some(2),
                    text: "true".to_owned(),
                }],
            })
            .expect("change params"),
        )),
    );
    let Message::Notification(error_diagnostics) = receive(&client) else {
        panic!("expected error diagnostics");
    };
    assert_eq!(
        error_diagnostics.method, "textDocument/publishDiagnostics",
        "{:?}",
        error_diagnostics.params
    );
    let diagnostics = error_diagnostics.params["diagnostics"]
        .as_array()
        .expect("diagnostic array");
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0]["severity"], 1);
    assert_eq!(diagnostics[0]["source"], "scatto");

    fs::write(root.join("src/main.scatto"), text).expect("save valid source to disk");
    send(
        &client,
        Message::Notification(notification(
            "textDocument/didClose",
            serde_json::to_value(DidCloseTextDocumentParams {
                text_document: TextDocumentIdentifier {
                    uri: source_uri.parse().expect("source URI"),
                },
            })
            .expect("close params"),
        )),
    );
    let Message::Notification(closed_diagnostics) = receive(&client) else {
        panic!("expected closed diagnostics");
    };
    assert_eq!(
        closed_diagnostics.method, "textDocument/publishDiagnostics",
        "{:?}",
        closed_diagnostics.params
    );
    assert_eq!(closed_diagnostics.params["diagnostics"], json!([]));

    send(
        &client,
        Message::Notification(notification("$/cancelRequest", json!({"id": "cancelled"}))),
    );
    send(
        &client,
        Message::Request(request(
            "cancelled",
            "textDocument/hover",
            json!({
                "textDocument": {"uri": source_uri},
                "position": {"line": 2, "character": 18},
            }),
        )),
    );
    let Message::Response(cancelled) = receive(&client) else {
        panic!("expected cancelled response");
    };
    assert_eq!(
        error_code(cancelled),
        lsp_server::ErrorCode::RequestCanceled as i32
    );

    send(
        &client,
        Message::Request(request("shutdown", "shutdown", Value::Null)),
    );
    let Message::Response(shutdown) = receive(&client) else {
        panic!("expected shutdown response");
    };
    ok_result(shutdown);
    send(
        &client,
        Message::Notification(notification("exit", Value::Null)),
    );
    server_thread
        .join()
        .expect("server thread")
        .expect("server result");
    fs::remove_dir_all(parent).expect("remove test project");
}
