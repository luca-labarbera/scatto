use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

use pulldown_cmark::{Event, Parser, Tag};
use scatto_build::{Project, PublicApi, PublicFunction, PublicModule, PublicType};
use serde_json::{Value, json};

use crate::{EXIT_DIAGNOSTIC, EXIT_USAGE, write_project_error};

const SCHEMA_VERSION: u32 = 1;
const SEARCH_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    Markdown,
    Html,
    Json,
}

impl Format {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "markdown" => Some(Self::Markdown),
            "html" => Some(Self::Html),
            "json" => Some(Self::Json),
            _ => None,
        }
    }

    const fn file_name(self) -> &'static str {
        match self {
            Self::Markdown => "index.md",
            Self::Html => "index.html",
            Self::Json => "index.json",
        }
    }
}

pub(crate) fn run(
    project: &Project,
    format: Format,
    output: Option<&Path>,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let api = match checked_api(project, format == Format::Json, stdout, stderr)? {
        ApiAttempt::Ready(api) => api,
        ApiAttempt::Exit(code) => return Ok(code),
    };

    let search = search_json(&api);
    if let Some(directory) = output {
        let directory = match prepare_output(directory) {
            Ok(directory) => directory,
            Err(error) => {
                writeln!(stderr, "scatto: {error}")?;
                return Ok(EXIT_USAGE);
            }
        };
        let rendered = match format {
            Format::Markdown => render_markdown(&api, project.root(), Some(&directory)),
            Format::Html => render_html(&api, project.root(), Some(&directory)),
            Format::Json => render_json(&api).to_string(),
        };
        let search = serde_json::to_string_pretty(&search)
            .map_err(|error| io::Error::other(format!("cannot serialize doc search: {error}")))?;
        if let Err(error) = write_output(
            &directory,
            format.file_name(),
            &rendered,
            "search.json",
            &search,
        ) {
            writeln!(stderr, "scatto: {error}")?;
            return Ok(EXIT_USAGE);
        }
        return Ok(0);
    }

    match format {
        Format::Markdown => {
            stdout.write_all(render_markdown(&api, project.root(), None).as_bytes())?
        }
        Format::Html => stdout.write_all(render_html(&api, project.root(), None).as_bytes())?,
        Format::Json => {
            let value = render_json(&api);
            let json = serde_json::to_string(&value)
                .map_err(|error| io::Error::other(format!("cannot serialize docs: {error}")))?;
            writeln!(stdout, "{json}")?;
        }
    }
    Ok(0)
}

pub(crate) fn check(
    project: &Project,
    json: bool,
    strict: bool,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let api = match checked_api(project, json, stdout, stderr)? {
        ApiAttempt::Ready(api) => api,
        ApiAttempt::Exit(code) => return Ok(code),
    };
    let report = check_report(project.root(), &api, strict);
    if json {
        let value = report.to_json();
        let value = serde_json::to_string(&value)
            .map_err(|error| io::Error::other(format!("cannot serialize doc check: {error}")))?;
        writeln!(stdout, "{value}")?;
    } else {
        for item in &report.missing {
            writeln!(
                stdout,
                "warning: missing documentation for {} `{}` ({}:{})",
                item.kind, item.id, item.source_path, item.line
            )?;
        }
        for item in &report.broken_references {
            writeln!(
                stdout,
                "warning: broken documentation reference `{}` in `{}` ({}:{}): {}",
                item.target, item.item, item.source_path, item.line, item.reason
            )?;
        }
        writeln!(
            stdout,
            "documentation check: {} ({} public items, {} documented, {} missing, {} broken, {})",
            report.status(),
            report.public_items,
            report.documented(),
            report.missing.len(),
            report.broken_references.len(),
            if strict { "strict" } else { "advisory" }
        )?;
    }
    Ok(if report.is_failure() {
        EXIT_DIAGNOSTIC
    } else {
        0
    })
}

enum ApiAttempt {
    Ready(PublicApi),
    Exit(u8),
}

fn checked_api(
    project: &Project,
    json: bool,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<ApiAttempt> {
    let documentation = match project.documentation() {
        Ok(documentation) => documentation,
        Err(error) => {
            return Ok(ApiAttempt::Exit(write_project_error(&error, stderr)?));
        }
    };
    if !documentation.report().success() {
        if json {
            let value = documentation.report().to_json().map_err(|error| {
                io::Error::other(format!("cannot serialize diagnostics: {error}"))
            })?;
            writeln!(stdout, "{value}")?;
        } else {
            stderr.write_all(documentation.report().render_human().as_bytes())?;
        }
        return Ok(ApiAttempt::Exit(EXIT_DIAGNOSTIC));
    }
    let Some(api) = documentation.api() else {
        writeln!(
            stderr,
            "scatto: documentation failed without a diagnostic report"
        )?;
        return Ok(ApiAttempt::Exit(EXIT_DIAGNOSTIC));
    };
    Ok(ApiAttempt::Ready(api.clone()))
}

fn prepare_output(path: &Path) -> Result<PathBuf, String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            return Err(format!(
                "documentation output is not a real directory: {}",
                path.display()
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(path).map_err(|error| {
                format!(
                    "cannot create documentation output {}: {error}",
                    path.display()
                )
            })?;
        }
        Err(error) => {
            return Err(format!(
                "cannot inspect documentation output {}: {error}",
                path.display()
            ));
        }
    }
    fs::canonicalize(path).map_err(|error| {
        format!(
            "cannot resolve documentation output {}: {error}",
            path.display()
        )
    })
}

fn write_output(
    directory: &Path,
    index_name: &str,
    index: &str,
    search_name: &str,
    search: &str,
) -> Result<(), String> {
    let index_path = directory.join(index_name);
    scatto_package::write_atomic(&index_path, index.as_bytes()).map_err(|error| {
        format!(
            "cannot write documentation index {}: {error}",
            index_path.display()
        )
    })?;
    let search_path = directory.join(search_name);
    scatto_package::write_atomic(&search_path, search.as_bytes()).map_err(|error| {
        format!(
            "cannot write documentation search index {}: {error}",
            search_path.display()
        )
    })
}

struct CheckReport<'a> {
    api: &'a PublicApi,
    strict: bool,
    public_items: usize,
    missing: Vec<MissingDocumentation>,
    broken_references: Vec<BrokenReference>,
}

struct MissingDocumentation {
    id: String,
    kind: String,
    module: String,
    name: String,
    source_path: String,
    line: usize,
}

struct BrokenReference {
    item: String,
    source_path: String,
    line: usize,
    target: String,
    reason: &'static str,
}

impl CheckReport<'_> {
    fn documented(&self) -> usize {
        self.public_items.saturating_sub(self.missing.len())
    }

    fn status(&self) -> &'static str {
        if self.missing.is_empty() && self.broken_references.is_empty() {
            "pass"
        } else if self.strict {
            "fail"
        } else {
            "warning"
        }
    }

    fn is_failure(&self) -> bool {
        self.strict && !(self.missing.is_empty() && self.broken_references.is_empty())
    }

    fn to_json(&self) -> Value {
        json!({
            "schema_version": 1,
            "package": self.api.package,
            "revision": self.api.revision,
            "strict": self.strict,
            "status": self.status(),
            "public_items": self.public_items,
            "documented": self.documented(),
            "missing": self.missing.iter().map(|item| json!({
                "id": item.id,
                "kind": item.kind,
                "module": item.module,
                "name": item.name,
                "source_path": item.source_path,
                "line": item.line,
            })).collect::<Vec<_>>(),
            "broken_references": self.broken_references.iter().map(|item| json!({
                "item": item.item,
                "source_path": item.source_path,
                "line": item.line,
                "target": item.target,
                "reason": item.reason,
            })).collect::<Vec<_>>(),
            "coverage": {
                "missing_docs": "complete",
                "broken_references": "complete",
                "stale_examples": "not_implemented",
            },
        })
    }
}

fn check_report<'a>(project_root: &Path, api: &'a PublicApi, strict: bool) -> CheckReport<'a> {
    let mut public_items = 0;
    let mut missing = Vec::new();
    let mut broken_references = Vec::new();
    for module in &api.modules {
        for function in &module.functions {
            public_items += 1;
            broken_references.extend(check_docs(
                project_root,
                &function.id,
                &function.source_path,
                function.line,
                function.docs.as_deref(),
            ));
            if missing_docs(function.docs.as_deref()) {
                missing.push(MissingDocumentation {
                    id: function.id.clone(),
                    kind: "function".to_owned(),
                    module: module.path.clone(),
                    name: function.name.clone(),
                    source_path: function.source_path.clone(),
                    line: function.line,
                });
            }
        }
        for declaration in &module.types {
            public_items += 1;
            broken_references.extend(check_docs(
                project_root,
                &declaration.id,
                &declaration.source_path,
                declaration.line,
                declaration.docs.as_deref(),
            ));
            if missing_docs(declaration.docs.as_deref()) {
                missing.push(MissingDocumentation {
                    id: declaration.id.clone(),
                    kind: declaration.kind.clone(),
                    module: module.path.clone(),
                    name: declaration.name.clone(),
                    source_path: declaration.source_path.clone(),
                    line: declaration.line,
                });
            }
            for field in &declaration.fields {
                public_items += 1;
                let id = format!("{}::field::{}", declaration.id, field.name);
                broken_references.extend(check_docs(
                    project_root,
                    &id,
                    &declaration.source_path,
                    declaration.line,
                    field.docs.as_deref(),
                ));
                if missing_docs(field.docs.as_deref()) {
                    missing.push(MissingDocumentation {
                        id,
                        kind: "field".to_owned(),
                        module: module.path.clone(),
                        name: field.name.clone(),
                        source_path: declaration.source_path.clone(),
                        line: declaration.line,
                    });
                }
            }
            for variant in &declaration.variants {
                public_items += 1;
                let id = format!("{}::variant::{}", declaration.id, variant.name);
                broken_references.extend(check_docs(
                    project_root,
                    &id,
                    &declaration.source_path,
                    declaration.line,
                    variant.docs.as_deref(),
                ));
                if missing_docs(variant.docs.as_deref()) {
                    missing.push(MissingDocumentation {
                        id,
                        kind: "variant".to_owned(),
                        module: module.path.clone(),
                        name: variant.name.clone(),
                        source_path: declaration.source_path.clone(),
                        line: declaration.line,
                    });
                }
            }
        }
    }
    CheckReport {
        api,
        strict,
        public_items,
        missing,
        broken_references,
    }
}

fn missing_docs(docs: Option<&str>) -> bool {
    docs.is_none_or(|docs| docs.trim().is_empty())
}

fn check_docs(
    project_root: &Path,
    item: &str,
    source_path: &str,
    line: usize,
    docs: Option<&str>,
) -> Vec<BrokenReference> {
    let Some(docs) = docs else {
        return Vec::new();
    };
    let mut seen = BTreeSet::new();
    let mut broken = Vec::new();
    for event in Parser::new(docs) {
        let destination = match event {
            Event::Start(Tag::Link { dest_url, .. })
            | Event::Start(Tag::Image { dest_url, .. }) => dest_url,
            _ => continue,
        };
        let Some(target) = local_reference(&destination) else {
            continue;
        };
        if !seen.insert(target.clone()) {
            continue;
        }
        if let Err(reason) = resolve_doc_reference(project_root, source_path, &target) {
            broken.push(BrokenReference {
                item: item.to_owned(),
                source_path: source_path.to_owned(),
                line,
                target,
                reason,
            });
        }
    }
    broken
}

fn local_reference(destination: &str) -> Option<String> {
    let destination = destination.trim();
    if destination.is_empty()
        || destination.starts_with('#')
        || destination.starts_with("//")
        || has_uri_scheme(destination)
    {
        return None;
    }
    let path = destination
        .split(['#', '?'])
        .next()
        .unwrap_or_default()
        .trim();
    (!path.is_empty()).then(|| percent_decode(path))
}

fn has_uri_scheme(destination: &str) -> bool {
    let Some(colon) = destination.find(':') else {
        return false;
    };
    let scheme = &destination[..colon];
    !scheme.is_empty()
        && scheme.bytes().enumerate().all(|(index, byte)| {
            byte.is_ascii_alphabetic()
                || (index > 0 && (byte.is_ascii_digit() || matches!(byte, b'+' | b'-' | b'.')))
        })
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) =
                (hex_value(bytes[index + 1]), hex_value(bytes[index + 2]))
        {
            output.push((high << 4) | low);
            index += 3;
            continue;
        }
        output.push(bytes[index]);
        index += 1;
    }
    String::from_utf8(output).unwrap_or_else(|_| input.to_owned())
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn resolve_doc_reference(
    project_root: &Path,
    source_path: &str,
    target: &str,
) -> Result<(), &'static str> {
    let source_directory = project_root
        .join(source_path)
        .parent()
        .ok_or("source path has no parent")?
        .to_path_buf();
    let joined = if let Some(root_relative) = target.strip_prefix('/') {
        project_root.join(root_relative)
    } else {
        source_directory.join(target)
    };
    let normalized = normalize_path(&joined);
    if !normalized.starts_with(project_root) {
        return Err("reference escapes the project root");
    }
    let resolved = match fs::canonicalize(&joined) {
        Ok(resolved) => resolved,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let ancestor = canonicalize_existing_ancestor(&joined)
                .map_err(|_| "reference target cannot be resolved")?;
            if !ancestor.starts_with(project_root) {
                return Err("reference resolves outside the project root");
            }
            return Err("reference target does not exist");
        }
        Err(_) => return Err("reference target cannot be resolved"),
    };
    if !resolved.starts_with(project_root) {
        return Err("reference resolves outside the project root");
    }
    Ok(())
}

fn canonicalize_existing_ancestor(path: &Path) -> io::Result<PathBuf> {
    let mut candidate = path;
    loop {
        match fs::canonicalize(candidate) {
            Ok(resolved) => return Ok(resolved),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                candidate = candidate.parent().ok_or(error)?;
            }
            Err(error) => return Err(error),
        }
    }
}

fn normalize_path(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                normalized.pop();
            }
            Component::CurDir => {}
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => {
                normalized.push(component.as_os_str());
            }
        }
    }
    normalized
}

fn render_json(api: &PublicApi) -> Value {
    json!({
        "schema_version": SCHEMA_VERSION,
        "package": api.package,
        "version": api.version,
        "edition": api.edition,
        "revision": api.revision,
        "modules": api.modules.iter().map(module_json).collect::<Vec<_>>(),
    })
}

fn module_json(module: &PublicModule) -> Value {
    json!({
        "path": module.path,
        "source_path": module.source_path,
        "functions": module.functions.iter().map(function_json).collect::<Vec<_>>(),
        "types": module.types.iter().map(type_json).collect::<Vec<_>>(),
    })
}

fn function_json(function: &PublicFunction) -> Value {
    json!({
        "id": function.id,
        "name": function.name,
        "signature": function.signature,
        "is_async": function.is_async,
        "type_parameters": function.type_parameters,
        "parameters": function.parameters.iter().map(|parameter| json!({
            "name": parameter.name,
            "type": parameter.ty,
            "contains_resource": parameter.contains_resource,
        })).collect::<Vec<_>>(),
        "return_type": function.return_type,
        "effects": function.effects,
        "contains_resource": function.contains_resource,
        "docs": function.docs,
        "source_path": function.source_path,
        "line": function.line,
    })
}

fn type_json(declaration: &PublicType) -> Value {
    json!({
        "id": declaration.id,
        "name": declaration.name,
        "kind": declaration.kind,
        "signature": declaration.signature,
        "type_parameters": declaration.type_parameters,
        "fields": declaration.fields.iter().map(|field| json!({
            "name": field.name,
            "type": field.ty,
            "docs": field.docs,
        })).collect::<Vec<_>>(),
        "private_fields_omitted": declaration.private_fields_omitted,
        "variants": declaration.variants.iter().map(|variant| json!({
            "name": variant.name,
            "payload": variant.payload,
            "docs": variant.docs,
        })).collect::<Vec<_>>(),
        "docs": declaration.docs,
        "source_path": declaration.source_path,
        "line": declaration.line,
    })
}

fn search_json(api: &PublicApi) -> Value {
    let mut entries = Vec::new();
    for module in &api.modules {
        for function in &module.functions {
            entries.push(json!({
                "id": function.id,
                "kind": "function",
                "module": module.path,
                "name": function.name,
                "signature": function.signature,
                "docs": function.docs,
            }));
        }
        for declaration in &module.types {
            entries.push(json!({
                "id": declaration.id,
                "kind": declaration.kind,
                "module": module.path,
                "name": declaration.name,
                "signature": declaration.signature,
                "docs": declaration.docs,
            }));
        }
    }
    json!({
        "schema_version": SEARCH_SCHEMA_VERSION,
        "package": api.package,
        "revision": api.revision,
        "entries": entries,
    })
}

fn render_markdown(api: &PublicApi, project_root: &Path, output: Option<&Path>) -> String {
    let mut text = format!(
        "# {}\n\nVersion `{}`  \nEdition `{}`  \nRevision `{}`\n\n",
        api.package, api.version, api.edition, api.revision
    );
    if api.modules.iter().all(module_is_empty) {
        text.push_str("No public API items.\n");
        return text;
    }
    for module in &api.modules {
        text.push_str(&format!("## Module `{}`\n\n", module.path));
        if module.functions.is_empty() && module.types.is_empty() {
            text.push_str("No public API items.\n\n");
            continue;
        }
        if !module.functions.is_empty() {
            text.push_str("### Functions\n\n");
            for function in &module.functions {
                let anchor = anchor_id(&function.id);
                text.push_str(&format!("<a id=\"{anchor}\"></a>\n"));
                text.push_str("#### Function\n\n");
                text.push_str(&format!("```scatto\n{}\n```\n\n", function.signature));
                if let Some(docs) = &function.docs {
                    text.push_str(&escape_markdown(docs));
                    text.push_str("\n\n");
                }
                if !function.effects.is_empty() {
                    text.push_str(&format!("- Effects: `{}`\n", function.effects.join(", ")));
                }
                if function.contains_resource {
                    text.push_str("- Ownership: affine values must be used or discharged\n");
                }
                text.push_str(&format!(
                    "- Source: {}\n",
                    markdown_source_link(
                        &function.source_path,
                        function.line,
                        project_root,
                        output
                    )
                ));
                text.push('\n');
            }
        }
        if !module.types.is_empty() {
            text.push_str("### Types\n\n");
            for declaration in &module.types {
                let anchor = anchor_id(&declaration.id);
                text.push_str(&format!("<a id=\"{anchor}\"></a>\n"));
                text.push_str("#### Type\n\n");
                text.push_str(&format!("```scatto\n{}\n```\n\n", declaration.signature));
                if let Some(docs) = &declaration.docs {
                    text.push_str(&escape_markdown(docs));
                    text.push_str("\n\n");
                }
                if !declaration.fields.is_empty() {
                    text.push_str("Fields:\n\n");
                    for field in &declaration.fields {
                        text.push_str(&format!("- `{}: {}`", field.name, field.ty));
                        if let Some(docs) = &field.docs {
                            text.push_str(": ");
                            text.push_str(&escape_markdown(docs));
                        }
                        text.push('\n');
                    }
                    text.push('\n');
                }
                if declaration.private_fields_omitted > 0 {
                    text.push_str(&format!(
                        "Private fields omitted: {}\n\n",
                        declaration.private_fields_omitted
                    ));
                }
                if !declaration.variants.is_empty() {
                    text.push_str("Variants:\n\n");
                    for variant in &declaration.variants {
                        text.push_str(&format!("- `{}`", variant.name));
                        if !variant.payload.is_empty() {
                            text.push_str(&format!("({})", variant.payload.join(", ")));
                        }
                        if let Some(docs) = &variant.docs {
                            text.push_str(": ");
                            text.push_str(&escape_markdown(docs));
                        }
                        text.push('\n');
                    }
                    text.push('\n');
                }
                text.push_str(&format!(
                    "- Source: {}\n\n",
                    markdown_source_link(
                        &declaration.source_path,
                        declaration.line,
                        project_root,
                        output
                    )
                ));
            }
        }
    }
    text
}

fn render_html(api: &PublicApi, project_root: &Path, output: Option<&Path>) -> String {
    let mut text = String::from(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<style>body{max-width:72rem;margin:0 auto;padding:2rem 1.25rem;font:16px/1.55 -apple-system,BlinkMacSystemFont,\"Segoe UI\",sans-serif;color:#1f2937;background:#fff}h1,h2,h3,h4,h5{line-height:1.2}h1{font-size:2rem;border-bottom:3px solid #F97316;padding-bottom:.5rem}code{font-family:ui-monospace,SFMono-Regular,Menlo,monospace;background:#f6f7f9;padding:.1rem .3rem;border-radius:3px}pre{overflow:auto;padding:1rem;background:#1f2937;color:#fff;border-radius:6px}pre code{background:none;padding:0;color:inherit}a{color:#c2410c}section{margin:1.5rem 0}</style>\n",
    );
    text.push_str(&format!(
        "<title>{} API</title>\n</head>\n<body>\n",
        escape_html(&api.package)
    ));
    text.push_str(&format!("<h1>{}</h1>\n", escape_html(&api.package)));
    text.push_str(&format!(
        "<p>Version <code>{}</code> · Edition <code>{}</code> · Revision <code>{}</code></p>\n",
        escape_html(&api.version),
        escape_html(&api.edition),
        escape_html(&api.revision)
    ));
    if api.modules.iter().all(module_is_empty) {
        text.push_str("<p>No public API items.</p>\n");
    }
    for module in &api.modules {
        text.push_str(&format!(
            "<h2 id=\"module-{}\">Module <code>{}</code></h2>\n",
            anchor_id(&module.path),
            escape_html(&module.path)
        ));
        if module.functions.is_empty() && module.types.is_empty() {
            text.push_str("<p>No public API items.</p>\n");
            continue;
        }
        if !module.functions.is_empty() {
            text.push_str("<h3>Functions</h3>\n");
            for function in &module.functions {
                text.push_str(&format!("<section id=\"{}\">\n", anchor_id(&function.id)));
                text.push_str(&format!(
                    "<h4><code>{}</code></h4>\n",
                    escape_html(&function.signature)
                ));
                if let Some(docs) = &function.docs {
                    text.push_str(&format!(
                        "<p>{}</p>\n",
                        escape_html(docs).replace('\n', "<br>\n")
                    ));
                }
                if !function.effects.is_empty() {
                    text.push_str(&format!(
                        "<p>Effects: <code>{}</code></p>\n",
                        escape_html(&function.effects.join(", "))
                    ));
                }
                if function.contains_resource {
                    text.push_str("<p>Ownership: affine values must be used or discharged.</p>\n");
                }
                text.push_str(&format!(
                    "<p>Source: {}</p>\n",
                    html_source_link(&function.source_path, function.line, project_root, output)
                ));
                text.push_str("</section>\n");
            }
        }
        if !module.types.is_empty() {
            text.push_str("<h3>Types</h3>\n");
            for declaration in &module.types {
                text.push_str(&format!(
                    "<section id=\"{}\">\n",
                    anchor_id(&declaration.id)
                ));
                text.push_str(&format!(
                    "<h4><code>{}</code></h4>\n",
                    escape_html(&declaration.signature)
                ));
                if let Some(docs) = &declaration.docs {
                    text.push_str(&format!(
                        "<p>{}</p>\n",
                        escape_html(docs).replace('\n', "<br>\n")
                    ));
                }
                if !declaration.fields.is_empty() {
                    text.push_str("<h5>Fields</h5>\n<ul>\n");
                    for field in &declaration.fields {
                        let docs = field
                            .docs
                            .as_deref()
                            .map(|docs| format!(": {}", escape_html(docs)))
                            .unwrap_or_default();
                        text.push_str(&format!(
                            "<li><code>{}: {}</code>{}</li>\n",
                            escape_html(&field.name),
                            escape_html(&field.ty),
                            docs
                        ));
                    }
                    text.push_str("</ul>\n");
                }
                if declaration.private_fields_omitted > 0 {
                    text.push_str(&format!(
                        "<p>Private fields omitted: {}</p>\n",
                        declaration.private_fields_omitted
                    ));
                }
                if !declaration.variants.is_empty() {
                    text.push_str("<h5>Variants</h5>\n<ul>\n");
                    for variant in &declaration.variants {
                        let payload = if variant.payload.is_empty() {
                            String::new()
                        } else {
                            format!("({})", escape_html(&variant.payload.join(", ")))
                        };
                        let docs = variant
                            .docs
                            .as_deref()
                            .map(|docs| format!(": {}", escape_html(docs)))
                            .unwrap_or_default();
                        text.push_str(&format!(
                            "<li><code>{}{}</code>{}</li>\n",
                            escape_html(&variant.name),
                            payload,
                            docs
                        ));
                    }
                    text.push_str("</ul>\n");
                }
                text.push_str(&format!(
                    "<p>Source: {}</p>\n</section>\n",
                    html_source_link(
                        &declaration.source_path,
                        declaration.line,
                        project_root,
                        output
                    )
                ));
            }
        }
    }
    text.push_str("</body>\n</html>\n");
    text
}

fn module_is_empty(module: &PublicModule) -> bool {
    module.functions.is_empty() && module.types.is_empty()
}

fn anchor_id(id: &str) -> String {
    let mut result = String::with_capacity(id.len());
    for character in id.chars() {
        if character.is_ascii_alphanumeric() {
            result.push(character.to_ascii_lowercase());
        } else if !result.ends_with('-') {
            result.push('-');
        }
    }
    result.trim_matches('-').to_owned()
}

fn escape_html(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' => output.push_str("&quot;"),
            '\'' => output.push_str("&#39;"),
            _ => output.push(character),
        }
    }
    output
}

fn escape_markdown(value: &str) -> String {
    escape_html(value)
}

fn markdown_source_link(
    source_path: &str,
    line: usize,
    project_root: &Path,
    output: Option<&Path>,
) -> String {
    let href = source_href(source_path, line, project_root, output);
    format!("[{}:{}](<{}>)", source_path, line, href)
}

fn html_source_link(
    source_path: &str,
    line: usize,
    project_root: &Path,
    output: Option<&Path>,
) -> String {
    let href = source_href(source_path, line, project_root, output);
    format!(
        "<a href=\"{}\">{}:{}</a>",
        escape_html(&href),
        escape_html(source_path),
        line
    )
}

fn source_href(
    source_path: &str,
    line: usize,
    project_root: &Path,
    output: Option<&Path>,
) -> String {
    let mut path = match output {
        Some(output) => relative_path(output, &project_root.join(source_path)),
        None => source_path.to_owned(),
    };
    path.push_str(&format!("#L{line}"));
    path
}

fn relative_path(from: &Path, to: &Path) -> String {
    let from = from.components().collect::<Vec<_>>();
    let to = to.components().collect::<Vec<_>>();
    let mut common = 0;
    while common < from.len() && common < to.len() && from[common] == to[common] {
        common += 1;
    }
    let mut result = Vec::new();
    for component in &from[common..] {
        if !matches!(component, Component::Normal(_)) {
            continue;
        }
        result.push("..".to_owned());
    }
    for component in &to[common..] {
        result.push(component.as_os_str().to_string_lossy().into_owned());
    }
    result.join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_escaping_and_anchors_are_deterministic() {
        assert_eq!(
            escape_html("<script>alert('x') & \"y\"</script>"),
            "&lt;script&gt;alert(&#39;x&#39;) &amp; &quot;y&quot;&lt;/script&gt;"
        );
        assert_eq!(anchor_id("hello::main::fn::greet"), "hello-main-fn-greet");
    }

    #[test]
    fn relative_paths_link_from_an_output_directory() {
        assert_eq!(
            relative_path(
                Path::new("/work/project/docs/api"),
                Path::new("/work/project/src/main.sctt")
            ),
            "../../src/main.sctt"
        );
    }

    #[test]
    fn local_reference_classifies_markdown_destinations() {
        assert_eq!(
            local_reference("../docs/guide.md#start"),
            Some("../docs/guide.md".to_owned())
        );
        assert_eq!(
            local_reference("images/with%20space.png?raw=1"),
            Some("images/with space.png".to_owned())
        );
        assert_eq!(local_reference("#section"), None);
        assert_eq!(local_reference("//example.com/guide.md"), None);
        assert_eq!(local_reference("https://example.com/guide.md"), None);
        assert_eq!(local_reference("mailto:docs@example.com"), None);
    }
}
