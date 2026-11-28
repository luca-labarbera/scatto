//! Standard-input Language Server Protocol adapter for the Scatto semantic database.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::str::FromStr;

use lsp_server::{Connection, ErrorCode, Message, Notification, Request, RequestId, Response};
use lsp_types::{
    CancelParams, DiagnosticSeverity, DidChangeTextDocumentParams, DidCloseTextDocumentParams,
    DidOpenTextDocumentParams, GotoDefinitionResponse, Hover, HoverContents, HoverParams,
    HoverProviderCapability, InitializeParams, InitializeResult, Location, MarkupContent,
    MarkupKind, OneOf, Position, PositionEncodingKind, PublishDiagnosticsParams, Range,
    ServerCapabilities, ServerInfo, TextDocumentContentChangeEvent, TextDocumentPositionParams,
    TextDocumentSyncCapability, TextDocumentSyncKind, TextDocumentSyncOptions, Uri,
};
use scatto_build::Project;
use scatto_db::{DefinitionInfo, HoverInfo, WorkspaceState};
use scatto_diagnostics::{Diagnostic as ScattoDiagnostic, Severity as ScattoSeverity};
use scatto_source::{DEFAULT_MAX_FILE_BYTES, SourceLimits, Vfs};
use serde_json::{Value, json};

const SERVER_NAME: &str = "scatto-lsp";

#[derive(Debug)]
pub enum ServerError {
    Io(io::Error),
    Protocol(String),
    Project(scatto_build::ProjectError),
    Source(scatto_source::SourceError),
    Workspace(String),
    InvalidPath(String),
}

impl fmt::Display for ServerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(formatter),
            Self::Protocol(message) => formatter.write_str(message),
            Self::Project(error) => error.fmt(formatter),
            Self::Source(error) => error.fmt(formatter),
            Self::Workspace(message) => formatter.write_str(message),
            Self::InvalidPath(path) => write!(formatter, "invalid source path: {path}"),
        }
    }
}

impl Error for ServerError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Project(error) => Some(error),
            Self::Source(error) => Some(error),
            Self::Protocol(_) | Self::Workspace(_) | Self::InvalidPath(_) => None,
        }
    }
}

impl From<io::Error> for ServerError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<scatto_build::ProjectError> for ServerError {
    fn from(error: scatto_build::ProjectError) -> Self {
        Self::Project(error)
    }
}

impl From<scatto_source::SourceError> for ServerError {
    fn from(error: scatto_source::SourceError) -> Self {
        Self::Source(error)
    }
}

impl From<lsp_server::ProtocolError> for ServerError {
    fn from(error: lsp_server::ProtocolError) -> Self {
        Self::Protocol(error.to_string())
    }
}

/// Runs the stdio language server until the client requests shutdown and exit.
pub fn run_stdio() -> Result<(), ServerError> {
    let (connection, threads) = Connection::stdio();
    let result = run_connection(connection);
    if result.is_ok() {
        threads.join()?;
    }
    result
}

/// Runs an already-connected server. Used by stdio startup and in-memory tests.
pub fn run_connection(connection: Connection) -> Result<(), ServerError> {
    Server::new(connection).run()
}

#[derive(Debug, Clone)]
struct OpenDocument {
    version: i32,
}

struct Server {
    connection: Connection,
    root: Option<PathBuf>,
    workspace: WorkspaceState,
    disk_sources: BTreeMap<String, String>,
    open_documents: BTreeMap<String, OpenDocument>,
    cancelled: BTreeSet<RequestId>,
    shutdown_requested: bool,
}

impl Server {
    fn new(connection: Connection) -> Self {
        Self {
            connection,
            root: None,
            workspace: WorkspaceState::new(),
            disk_sources: BTreeMap::new(),
            open_documents: BTreeMap::new(),
            cancelled: BTreeSet::new(),
            shutdown_requested: false,
        }
    }

    fn run(mut self) -> Result<(), ServerError> {
        let (initialize_id, initialize_params) = self.connection.initialize_start()?;
        let params =
            serde_json::from_value::<InitializeParams>(initialize_params).map_err(|error| {
                ServerError::Protocol(format!("invalid initialize params: {error}"))
            })?;
        let result = self.initialize(params)?;
        self.connection.initialize_finish(
            initialize_id,
            serde_json::to_value(result)
                .map_err(|error| ServerError::Protocol(error.to_string()))?,
        )?;
        self.publish_diagnostics()?;

        loop {
            match self.connection.receiver.recv() {
                Ok(Message::Request(request)) => self.handle_request(request)?,
                Ok(Message::Notification(notification)) => {
                    if self.handle_notification(notification)? {
                        return Ok(());
                    }
                }
                Ok(Message::Response(_)) => {}
                Err(_) => return Ok(()),
            }
        }
    }

    fn initialize(&mut self, params: InitializeParams) -> Result<InitializeResult, ServerError> {
        #[allow(deprecated)]
        let legacy_root = params.root_uri;
        let root = params
            .workspace_folders
            .and_then(|folders| folders.into_iter().next())
            .map(|folder| folder.uri)
            .or(legacy_root);
        if let Some(root_uri) = root {
            let root = uri_to_path(&root_uri)?;
            self.load_project(root)?;
        }

        Ok(InitializeResult {
            capabilities: ServerCapabilities {
                position_encoding: Some(PositionEncodingKind::UTF16),
                text_document_sync: Some(TextDocumentSyncCapability::Options(
                    TextDocumentSyncOptions {
                        open_close: Some(true),
                        change: Some(TextDocumentSyncKind::INCREMENTAL),
                        will_save: Some(false),
                        will_save_wait_until: Some(false),
                        save: Some(lsp_types::TextDocumentSyncSaveOptions::Supported(false)),
                    },
                )),
                hover_provider: Some(HoverProviderCapability::Simple(true)),
                definition_provider: Some(OneOf::Left(true)),
                ..ServerCapabilities::default()
            },
            server_info: Some(ServerInfo {
                name: SERVER_NAME.to_owned(),
                version: Some(env!("CARGO_PKG_VERSION").to_owned()),
            }),
        })
    }

    fn load_project(&mut self, root: PathBuf) -> Result<(), ServerError> {
        let project = Project::open(&root)?;
        let root = project.root().to_path_buf();
        let paths = project.source_paths(false)?;
        let mut vfs = Vfs::new(&root, SourceLimits::default())?;
        let mut sources = Vec::with_capacity(paths.len());
        for path in paths {
            let source = vfs.load(&path)?;
            let path = source.path().to_owned();
            let text = source.text().to_owned();
            self.disk_sources.insert(path.clone(), text.clone());
            sources.push((path, text));
        }
        self.workspace = WorkspaceState::from_sources(sources).map_err(ServerError::Workspace)?;
        self.root = Some(root);
        Ok(())
    }

    fn handle_request(&mut self, request: Request) -> Result<(), ServerError> {
        if self.cancelled.remove(&request.id) {
            return self.send_rpc_error(
                request.id,
                ErrorCode::RequestCanceled as i32,
                "request cancelled",
            );
        }
        if self.shutdown_requested {
            return self.send_rpc_error(
                request.id,
                ErrorCode::InvalidRequest as i32,
                "server is shutting down",
            );
        }

        match request.method.as_str() {
            "shutdown" => {
                self.shutdown_requested = true;
                self.send_response(Response::new_ok(request.id, Value::Null))
            }
            "textDocument/hover" => match self.hover(request.params) {
                Ok(result) => self.send_response(Response::new_ok(request.id, result)),
                Err(error) => self.send_rpc_error(request.id, error.0, &error.1),
            },
            "textDocument/definition" => match self.definition(request.params) {
                Ok(result) => self.send_response(Response::new_ok(request.id, result)),
                Err(error) => self.send_rpc_error(request.id, error.0, &error.1),
            },
            _ => self.send_rpc_error(
                request.id,
                ErrorCode::MethodNotFound as i32,
                &format!("unsupported method `{}`", request.method),
            ),
        }
    }

    fn handle_notification(&mut self, notification: Notification) -> Result<bool, ServerError> {
        match notification.method.as_str() {
            "exit" => return Ok(true),
            "initialized" => {}
            "textDocument/didOpen" => {
                if let Err(error) = self.did_open(notification.params) {
                    self.show_error(&error.to_string())?;
                }
                self.publish_diagnostics()?;
            }
            "textDocument/didChange" => {
                if let Err(error) = self.did_change(notification.params) {
                    self.show_error(&error.to_string())?;
                }
                self.publish_diagnostics()?;
            }
            "textDocument/didClose" => {
                if let Err(error) = self.did_close(notification.params) {
                    self.show_error(&error.to_string())?;
                }
                self.publish_diagnostics()?;
            }
            "$/cancelRequest" => {
                let params = serde_json::from_value::<CancelParams>(notification.params)
                    .map_err(|error| ServerError::Protocol(error.to_string()))?;
                self.cancelled.insert(request_id(params.id));
            }
            _ => {}
        }
        Ok(false)
    }

    fn did_open(&mut self, params: Value) -> Result<(), ServerError> {
        let params = serde_json::from_value::<DidOpenTextDocumentParams>(params)
            .map_err(|error| ServerError::Protocol(error.to_string()))?;
        let path = self.source_path(&params.text_document.uri)?;
        let text = params.text_document.text;
        check_text_size(&text)?;
        self.workspace
            .upsert(path.clone(), text)
            .map_err(ServerError::Workspace)?;
        self.open_documents.insert(
            path,
            OpenDocument {
                version: params.text_document.version,
            },
        );
        Ok(())
    }

    fn did_change(&mut self, params: Value) -> Result<(), ServerError> {
        let params = serde_json::from_value::<DidChangeTextDocumentParams>(params)
            .map_err(|error| ServerError::Protocol(error.to_string()))?;
        let path = self.source_path(&params.text_document.uri)?;
        let mut text = self
            .workspace
            .text(&path)
            .ok_or_else(|| ServerError::InvalidPath(path.clone()))?
            .to_owned();
        for change in params.content_changes {
            apply_change(&mut text, change)?;
        }
        check_text_size(&text)?;
        self.workspace
            .upsert(path.clone(), text)
            .map_err(ServerError::Workspace)?;
        self.open_documents
            .entry(path)
            .and_modify(|document| document.version = params.text_document.version)
            .or_insert(OpenDocument {
                version: params.text_document.version,
            });
        Ok(())
    }

    fn did_close(&mut self, params: Value) -> Result<(), ServerError> {
        let params = serde_json::from_value::<DidCloseTextDocumentParams>(params)
            .map_err(|error| ServerError::Protocol(error.to_string()))?;
        let path = self.source_path(&params.text_document.uri)?;
        self.open_documents.remove(&path);
        let root = self
            .root
            .as_ref()
            .ok_or_else(|| ServerError::Workspace("no workspace root".to_owned()))?;
        let mut vfs = Vfs::new(root, SourceLimits::default())?;
        match vfs.load(&path) {
            Ok(source) => {
                let text = source.text().to_owned();
                self.disk_sources.insert(path.clone(), text.clone());
                self.workspace
                    .upsert(path, text)
                    .map_err(ServerError::Workspace)?;
            }
            Err(scatto_source::SourceError::Io { source, .. })
                if source.kind() == io::ErrorKind::NotFound =>
            {
                self.disk_sources.remove(&path);
                self.workspace
                    .remove(&path)
                    .map_err(ServerError::Workspace)?;
            }
            Err(error) => return Err(ServerError::Source(error)),
        }
        Ok(())
    }

    fn hover(&self, params: Value) -> Result<Value, RpcFailure> {
        let params = parse_params::<HoverParams>(params)?;
        let (path, offset) = self.document_offset(&params.text_document_position_params)?;
        let Some(hover) = self.workspace.hover(&path, offset) else {
            return Ok(Value::Null);
        };
        let text = self
            .workspace
            .text(&path)
            .ok_or_else(|| RpcFailure::invalid_params("source text is unavailable"))?;
        let range = info_range(text, &hover);
        serde_json::to_value(Hover {
            contents: HoverContents::Markup(MarkupContent {
                kind: MarkupKind::Markdown,
                value: hover.markdown,
            }),
            range: Some(range),
        })
        .map_err(|error| RpcFailure::internal(error.to_string()))
    }

    fn definition(&self, params: Value) -> Result<Value, RpcFailure> {
        let params = parse_params::<TextDocumentPositionParams>(params)?;
        let (path, offset) = self.document_offset(&params)?;
        let Some(definition) = self.workspace.definition(&path, offset) else {
            return Ok(Value::Null);
        };
        let text = self
            .workspace
            .text(&definition.source_path)
            .ok_or_else(|| RpcFailure::internal("definition source text is unavailable"))?;
        let uri = self.uri_for_source(&definition.source_path)?;
        let response = GotoDefinitionResponse::Scalar(Location {
            uri,
            range: definition_range(text, &definition),
        });
        serde_json::to_value(response).map_err(|error| RpcFailure::internal(error.to_string()))
    }

    fn document_offset(
        &self,
        params: &TextDocumentPositionParams,
    ) -> Result<(String, usize), RpcFailure> {
        let path = self
            .source_path(&params.text_document.uri)
            .map_err(|error| RpcFailure::invalid_params(error.to_string()))?;
        let text = self
            .workspace
            .text(&path)
            .ok_or_else(|| RpcFailure::invalid_params("source text is unavailable"))?;
        let offset = position_to_offset(text, params.position)
            .ok_or_else(|| RpcFailure::invalid_params("position is outside the document"))?;
        Ok((path, offset))
    }

    fn source_path(&self, uri: &Uri) -> Result<String, ServerError> {
        let root = self
            .root
            .as_ref()
            .ok_or_else(|| ServerError::InvalidPath("no workspace root".to_owned()))?;
        let path = uri_to_path(uri)?;
        let path = canonicalize_existing_or_parent(&path);
        let relative = source_relative_path(root, &path)?;
        if !relative.ends_with(".sctt") || !relative.starts_with("src/") {
            return Err(ServerError::InvalidPath(relative));
        }
        Ok(relative)
    }

    fn uri_for_source(&self, path: &str) -> Result<Uri, RpcFailure> {
        let root = self
            .root
            .as_ref()
            .ok_or_else(|| RpcFailure::internal("no workspace root"))?;
        path_to_uri(&root.join(path)).map_err(|error| RpcFailure::internal(error.to_string()))
    }

    fn publish_diagnostics(&self) -> Result<(), ServerError> {
        let snapshot = self.workspace.snapshot();
        let Some(root) = self.root.as_ref() else {
            return Ok(());
        };
        let mut by_path = BTreeMap::<String, Vec<lsp_types::Diagnostic>>::new();
        for diagnostic in &snapshot.checked.diagnostics {
            let Some(span) = &diagnostic.primary else {
                self.show_error(&format!("{}: {}", diagnostic.code, diagnostic.message))?;
                continue;
            };
            let Some(text) = self.workspace.text(span.path()) else {
                continue;
            };
            by_path
                .entry(span.path().to_owned())
                .or_default()
                .push(lsp_diagnostic(root, text, diagnostic, &self.workspace));
        }

        let mut paths = self.open_documents.keys().cloned().collect::<BTreeSet<_>>();
        paths.extend(by_path.keys().cloned());
        paths.extend(self.workspace.paths().map(str::to_owned));
        for path in paths {
            let diagnostics = by_path.remove(&path).unwrap_or_default();
            let uri = self
                .uri_for_source(&path)
                .map_err(|error| ServerError::Protocol(error.1))?;
            let version = self.open_documents.get(&path).map(|open| open.version);
            self.send_notification(Notification::new(
                "textDocument/publishDiagnostics".to_owned(),
                PublishDiagnosticsParams::new(uri, diagnostics, version),
            ))?;
        }
        Ok(())
    }

    fn show_error(&self, message: &str) -> Result<(), ServerError> {
        self.send_notification(Notification::new(
            "window/showMessage".to_owned(),
            json!({
                "type": 1,
                "message": message,
            }),
        ))
    }

    fn send_response(&self, response: Response) -> Result<(), ServerError> {
        self.connection
            .sender
            .send(Message::Response(response))
            .map_err(|_| ServerError::Protocol("client connection closed".to_owned()))
    }

    fn send_rpc_error(&self, id: RequestId, code: i32, message: &str) -> Result<(), ServerError> {
        self.send_response(Response::new_err(id, code, message.to_owned()))
    }

    fn send_notification(&self, notification: Notification) -> Result<(), ServerError> {
        self.connection
            .sender
            .send(Message::Notification(notification))
            .map_err(|_| ServerError::Protocol("client connection closed".to_owned()))
    }
}

struct RpcFailure(i32, String);

impl RpcFailure {
    fn invalid_params(message: impl Into<String>) -> Self {
        Self(ErrorCode::InvalidParams as i32, message.into())
    }

    fn internal(message: impl Into<String>) -> Self {
        Self(ErrorCode::InternalError as i32, message.into())
    }
}

fn parse_params<T: serde::de::DeserializeOwned>(params: Value) -> Result<T, RpcFailure> {
    serde_json::from_value(params).map_err(|error| RpcFailure::invalid_params(error.to_string()))
}

fn request_id(id: lsp_types::NumberOrString) -> RequestId {
    match id {
        lsp_types::NumberOrString::Number(value) => RequestId::from(value),
        lsp_types::NumberOrString::String(value) => RequestId::from(value),
    }
}

fn check_text_size(text: &str) -> Result<(), ServerError> {
    if text.len() > DEFAULT_MAX_FILE_BYTES {
        return Err(ServerError::Workspace(format!(
            "source file exceeds the {DEFAULT_MAX_FILE_BYTES}-byte limit"
        )));
    }
    Ok(())
}

fn apply_change(
    text: &mut String,
    change: TextDocumentContentChangeEvent,
) -> Result<(), ServerError> {
    let Some(range) = change.range else {
        *text = change.text;
        return Ok(());
    };
    let start = position_to_offset(text, range.start)
        .ok_or_else(|| ServerError::Workspace("change start is outside the document".to_owned()))?;
    let end = position_to_offset(text, range.end)
        .ok_or_else(|| ServerError::Workspace("change end is outside the document".to_owned()))?;
    if start > end {
        return Err(ServerError::Workspace(
            "change range is reversed".to_owned(),
        ));
    }
    text.replace_range(start..end, &change.text);
    Ok(())
}

fn position_to_offset(text: &str, position: Position) -> Option<usize> {
    let line_start = line_start_offset(text, position.line as usize)?;
    let line_end = text[line_start..]
        .find('\n')
        .map_or(text.len(), |offset| line_start + offset);
    let line = &text[line_start..line_end];
    let target = position.character as usize;
    let mut units = 0;
    for (offset, character) in line.char_indices() {
        if units == target {
            return Some(line_start + offset);
        }
        let next = units + character.len_utf16();
        if next > target {
            return None;
        }
        units = next;
    }
    (units == target).then_some(line_end)
}

fn line_start_offset(text: &str, target_line: usize) -> Option<usize> {
    if target_line == 0 {
        return Some(0);
    }
    let mut line = 0;
    for (offset, character) in text.char_indices() {
        if character == '\n' {
            line += 1;
            if line == target_line {
                return Some(offset + 1);
            }
        }
    }
    None
}

fn offset_to_position(text: &str, offset: usize) -> Position {
    let offset = offset.min(text.len());
    let offset = floor_char_boundary(text, offset);
    let prefix = &text[..offset];
    let line = prefix.bytes().filter(|byte| *byte == b'\n').count() as u32;
    let line_start = prefix.rfind('\n').map_or(0, |index| index + 1);
    Position {
        line,
        character: text[line_start..offset].encode_utf16().count() as u32,
    }
}

fn floor_char_boundary(text: &str, mut offset: usize) -> usize {
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

fn info_range(text: &str, hover: &HoverInfo) -> Range {
    Range {
        start: offset_to_position(text, hover.start_byte),
        end: offset_to_position(text, hover.end_byte),
    }
}

fn definition_range(text: &str, definition: &DefinitionInfo) -> Range {
    Range {
        start: offset_to_position(text, definition.start_byte),
        end: offset_to_position(text, definition.end_byte),
    }
}

fn lsp_diagnostic(
    root: &Path,
    text: &str,
    diagnostic: &ScattoDiagnostic,
    workspace: &WorkspaceState,
) -> lsp_types::Diagnostic {
    let span = diagnostic
        .primary
        .as_ref()
        .expect("primary diagnostic span is checked by caller");
    let severity = match diagnostic.severity {
        ScattoSeverity::Error => DiagnosticSeverity::ERROR,
        ScattoSeverity::Warning => DiagnosticSeverity::WARNING,
        ScattoSeverity::Info => DiagnosticSeverity::INFORMATION,
    };
    let message = match (&diagnostic.expected, &diagnostic.actual) {
        (Some(expected), Some(actual)) => {
            format!(
                "{}\nexpected: {expected}\nactual: {actual}",
                diagnostic.message
            )
        }
        (Some(expected), None) => format!("{}\nexpected: {expected}", diagnostic.message),
        (None, Some(actual)) => format!("{}\nactual: {actual}", diagnostic.message),
        (None, None) => diagnostic.message.clone(),
    };
    let related_information = diagnostic
        .related
        .iter()
        .filter_map(|related| {
            let text = workspace.text(related.span.path())?;
            let uri = path_to_uri(&root.join(related.span.path())).ok()?;
            Some(lsp_types::DiagnosticRelatedInformation {
                location: Location {
                    uri,
                    range: byte_range(text, related.span.start_byte(), related.span.end_byte()),
                },
                message: related.message.clone(),
            })
        })
        .collect::<Vec<_>>();
    lsp_types::Diagnostic {
        range: byte_range(text, span.start_byte(), span.end_byte()),
        severity: Some(severity),
        code: Some(lsp_types::NumberOrString::String(
            diagnostic.code.as_str().to_owned(),
        )),
        code_description: None,
        source: Some("scatto".to_owned()),
        message,
        related_information: (!related_information.is_empty()).then_some(related_information),
        tags: None,
        data: None,
    }
}

fn byte_range(text: &str, start: usize, end: usize) -> Range {
    let start = start.min(text.len());
    let end = end.max(start).min(text.len());
    Range {
        start: offset_to_position(text, start),
        end: offset_to_position(text, end),
    }
}

fn source_relative_path(root: &Path, path: &Path) -> Result<String, ServerError> {
    let relative = path
        .strip_prefix(root)
        .map_err(|_| ServerError::InvalidPath(path.display().to_string()))?;
    let mut components = Vec::new();
    for component in relative.components() {
        match component {
            Component::Normal(value) => components.push(
                value
                    .to_str()
                    .ok_or_else(|| ServerError::InvalidPath(path.display().to_string()))?,
            ),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(ServerError::InvalidPath(path.display().to_string()));
            }
        }
    }
    if components.is_empty() {
        return Err(ServerError::InvalidPath(path.display().to_string()));
    }
    Ok(components.join("/"))
}

fn canonicalize_existing_or_parent(path: &Path) -> PathBuf {
    if let Ok(canonical) = fs::canonicalize(path) {
        return canonical;
    }
    let Some(parent) = path.parent() else {
        return path.to_path_buf();
    };
    let Some(name) = path.file_name() else {
        return path.to_path_buf();
    };
    fs::canonicalize(parent)
        .map(|parent| parent.join(name))
        .unwrap_or_else(|_| path.to_path_buf())
}

fn uri_to_path(uri: &Uri) -> Result<PathBuf, ServerError> {
    if !uri
        .scheme()
        .is_some_and(|scheme| scheme.eq_lowercase("file"))
    {
        return Err(ServerError::InvalidPath(uri.to_string()));
    }
    if let Some(authority) = uri.authority()
        && !authority.as_str().is_empty()
        && authority.as_str() != "localhost"
    {
        return Err(ServerError::InvalidPath(uri.to_string()));
    }
    let decoded = uri
        .path()
        .as_estr()
        .decode()
        .into_string()
        .map_err(|_| ServerError::InvalidPath(uri.to_string()))?;
    let path = PathBuf::from(decoded.as_ref());
    if !path.is_absolute() {
        return Err(ServerError::InvalidPath(uri.to_string()));
    }
    Ok(path)
}

fn path_to_uri(path: &Path) -> Result<Uri, ServerError> {
    let path = path
        .to_str()
        .ok_or_else(|| ServerError::InvalidPath(path.display().to_string()))?;
    if !path.starts_with('/') {
        return Err(ServerError::InvalidPath(path.to_owned()));
    }
    let mut encoded = String::from("file://");
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'.' | b'_' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push('%');
            encoded.push_str(&format!("{byte:02X}"));
        }
    }
    Uri::from_str(&encoded).map_err(|_| ServerError::InvalidPath(path.to_owned()))
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    #[test]
    fn utf16_positions_handle_multibyte_and_crlf() {
        let text = "a😀b\r\nc\n";
        assert_eq!(
            position_to_offset(
                text,
                Position {
                    line: 0,
                    character: 3
                }
            ),
            Some(5)
        );
        assert_eq!(
            offset_to_position(text, 5),
            Position {
                line: 0,
                character: 3
            }
        );
        assert_eq!(
            position_to_offset(
                text,
                Position {
                    line: 1,
                    character: 1
                }
            ),
            Some(text.find('c').unwrap() + 1)
        );
    }

    #[test]
    fn incremental_changes_preserve_untouched_bytes() {
        let mut text = "fn main() -> Unit {\n}\n".to_owned();
        apply_change(
            &mut text,
            TextDocumentContentChangeEvent {
                range: Some(Range {
                    start: Position {
                        line: 0,
                        character: 19,
                    },
                    end: Position {
                        line: 1,
                        character: 0,
                    },
                }),
                range_length: None,
                text: "\n    \n".to_owned(),
            },
        )
        .unwrap();
        assert_eq!(text, "fn main() -> Unit {\n    \n}\n");
    }

    #[test]
    fn file_uris_round_trip_spaces_and_unicode() {
        let path = Path::new("/tmp/Scatto test/é.sctt");
        let uri = path_to_uri(path).unwrap();
        assert!(uri.as_str().contains("%20"));
        assert_eq!(uri_to_path(&uri).unwrap(), path);
    }

    #[test]
    fn legacy_source_extension_is_rejected() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "scatto-lsp-extension-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(root.join("src")).unwrap();
        let root = fs::canonicalize(root).unwrap();
        let uri = path_to_uri(&root.join("src/main.scatto")).unwrap();
        let (connection, _client) = Connection::memory();
        let mut server = Server::new(connection);
        server.root = Some(root.clone());

        assert!(matches!(
            server.source_path(&uri),
            Err(ServerError::InvalidPath(path)) if path.ends_with("src/main.scatto")
        ));

        fs::remove_dir_all(root).unwrap();
    }
}
