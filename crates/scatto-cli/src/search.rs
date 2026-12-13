use std::env;
use std::io::{self, Write};
use std::path::Path;

use scatto_build::{
    DependencyApi, MANIFEST_FILE_NAME, Project, PublicApi, PublicFunction, PublicModule, PublicType,
};
use scatto_diagnostics::DIAGNOSTIC_REGISTRY;
use serde_json::{Value, json};

use crate::{EXIT_INTERNAL, EXIT_USAGE, VersionInfo, discovery, recipes};

const SCHEMA_VERSION: u32 = 1;
const ASK_RESULT_LIMIT: usize = 5;
const SEARCH_STOP_WORDS: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "before", "by", "for", "from", "in", "into", "is",
    "it", "of", "on", "or", "the", "this", "to", "with",
];

const NO_PROJECT_WARNING: &str = "workspace public APIs and symbols are omitted because the current directory is not a Scatto project root";
const PUBLIC_SCOPE_WARNING: &str = "workspace search covers checked public APIs and attached docs from the project and its installed locked dependencies";

struct SearchItem {
    id: String,
    kind: &'static str,
    title: String,
    summary: String,
    source_ref: String,
    version: String,
    availability: String,
    signature: Option<String>,
    effects: Vec<String>,
    verified_fixture: Option<String>,
    score: u32,
}

enum WorkspaceApi {
    NoProject,
    Failed {
        revision: Option<String>,
        warning: String,
    },
    Ready(PublicApi, Vec<DependencyApi>),
}

#[derive(Clone, Copy)]
struct ApiSource<'a> {
    package: &'a str,
    version: &'a str,
    dependency: bool,
}

impl ApiSource<'_> {
    fn reference(self, path: &str, line: usize) -> String {
        if self.dependency {
            // The checked path is src/<alias>/<path below the package's src/>.
            let relative = path.splitn(3, '/').nth(2).unwrap_or(path);
            format!(
                "package:{}@{}/src/{relative}:{line}",
                self.package, self.version
            )
        } else {
            format!("{path}:{line}")
        }
    }
}

enum SearchFailure {
    Cursor(String),
    Registry(String),
}

pub(crate) struct RetrievalReport {
    query: String,
    revision: Option<String>,
    status: &'static str,
    results: Vec<SearchItem>,
    truncated: bool,
    offset: usize,
    cursor_fingerprint: u64,
    emit_next_cursor: bool,
    warnings: Vec<String>,
}

pub(crate) fn run(
    query: Option<&str>,
    json_output: bool,
    limit: u8,
    cursor: Option<&str>,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let Some(query) = query else {
        writeln!(stderr, "scatto: search requires a query")?;
        return Ok(EXIT_USAGE);
    };
    let query = match discovery::parse_query(query) {
        Ok(query) => query,
        Err(error) => {
            writeln!(stderr, "scatto: {error}")?;
            return Ok(EXIT_USAGE);
        }
    };

    if cursor.is_some() && !json_output {
        writeln!(stderr, "scatto: --cursor requires --json")?;
        return Ok(EXIT_USAGE);
    }

    let report = match retrieve_page(&query, usize::from(limit), cursor, None, json_output) {
        Ok(report) => report,
        Err(SearchFailure::Cursor(error)) => {
            writeln!(stderr, "scatto: invalid search cursor: {error}")?;
            return Ok(EXIT_USAGE);
        }
        Err(SearchFailure::Registry(error)) => {
            writeln!(stderr, "scatto: command registry error: {error}")?;
            return Ok(EXIT_INTERNAL);
        }
    };

    if json_output {
        writeln!(stdout, "{}", report.to_json())?;
    } else {
        write_human(&report.results, report.truncated, &report.warnings, stdout)?;
    }
    Ok(0)
}

pub(crate) fn ask(
    query: Option<&str>,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let Some(query) = query else {
        writeln!(stderr, "scatto: ask requires a query")?;
        return Ok(EXIT_USAGE);
    };
    let query = match discovery::parse_query(query) {
        Ok(query) => query,
        Err(error) => {
            writeln!(stderr, "scatto: {error}")?;
            return Ok(EXIT_USAGE);
        }
    };
    let report = match retrieve(&query, ASK_RESULT_LIMIT) {
        Ok(report) => report,
        Err(error) => {
            writeln!(stderr, "scatto: command registry error: {error}")?;
            return Ok(EXIT_INTERNAL);
        }
    };
    write_ask_answer(&report, stdout)?;
    Ok(0)
}

pub(crate) fn retrieve_ask_at(query: &str, root: &Path) -> Result<RetrievalReport, String> {
    retrieve_at(query, ASK_RESULT_LIMIT, Some(root))
}

pub(crate) fn bounded_ask_answer(mut report: RetrievalReport) -> Result<Value, String> {
    loop {
        let mut answer = Vec::new();
        write_ask_answer(&report, &mut answer).map_err(|error| error.to_string())?;
        let answer = String::from_utf8(answer).map_err(|error| error.to_string())?;
        let value = json!({
            "schema_version": 1,
            "revision": report.revision,
            "status": report.status,
            "answer": answer,
            "truncated": report.truncated,
        });
        let bytes = serde_json::to_vec(&value).map_err(|error| error.to_string())?;
        if bytes.len() <= crate::semantic::MAX_SEMANTIC_BYTES {
            return Ok(value);
        }
        // Keep at least one match when matches exist. Reporting no match
        // after dropping the entire evidence set would misrepresent retrieval.
        if report.results.len() <= 1 {
            return Err(format!(
                "ask answer exceeds the {}-byte response limit",
                crate::semantic::MAX_SEMANTIC_BYTES
            ));
        }
        report.results.pop();
        report.truncated = true;
    }
}

fn retrieve(query: &str, limit: usize) -> Result<RetrievalReport, String> {
    retrieve_at(query, limit, None)
}

pub(crate) fn retrieve_at(
    query: &str,
    limit: usize,
    root: Option<&Path>,
) -> Result<RetrievalReport, String> {
    retrieve_page(query, limit, None, root, false).map_err(|error| match error {
        SearchFailure::Cursor(message) | SearchFailure::Registry(message) => message,
    })
}

fn retrieve_page(
    query: &str,
    limit: usize,
    cursor: Option<&str>,
    root: Option<&Path>,
    emit_next_cursor: bool,
) -> Result<RetrievalReport, SearchFailure> {
    let command_hits = discovery::unified_command_hits(query).map_err(SearchFailure::Registry)?;
    let mut results = command_hits
        .into_iter()
        .map(|hit| SearchItem {
            source_ref: format!("cli:{}", hit.id),
            id: hit.id,
            kind: "command",
            title: hit.command,
            summary: hit.summary,
            version: VersionInfo::current().compiler.to_owned(),
            availability: hit.availability,
            signature: Some(hit.usage),
            effects: hit.side_effects,
            verified_fixture: None,
            score: hit.score,
        })
        .collect::<Vec<_>>();
    results.extend(diagnostic_results(query));
    results.extend(recipe_results(query));

    let workspace = current_workspace_api(root);
    let mut revision = None;
    let mut warnings = Vec::new();
    let mut incomplete = false;
    match workspace {
        WorkspaceApi::NoProject => warnings.push(NO_PROJECT_WARNING.to_owned()),
        WorkspaceApi::Failed {
            revision: checked_revision,
            warning,
        } => {
            revision = checked_revision;
            warnings.push(warning);
            incomplete = true;
        }
        WorkspaceApi::Ready(api, dependencies) => {
            revision = Some(api.revision);
            warnings.push(PUBLIC_SCOPE_WARNING.to_owned());
            let source = ApiSource {
                package: &api.package,
                version: &api.version,
                dependency: false,
            };
            api_results(source, &api.modules, query, &mut results);
            for dependency in dependencies {
                let source = ApiSource {
                    package: &dependency.package.to_string(),
                    version: &dependency.version,
                    dependency: true,
                };
                api_results(source, &dependency.modules, query, &mut results);
            }
        }
    }

    results.sort_by(|left, right| {
        right
            .score
            .cmp(&left.score)
            .then_with(|| left.id.cmp(&right.id))
    });
    let cursor_fingerprint = cursor_fingerprint(query, revision.as_deref(), limit, &results);
    let offset = cursor
        .map(|cursor| parse_cursor(cursor, cursor_fingerprint))
        .transpose()
        .map_err(SearchFailure::Cursor)?
        .unwrap_or(0);
    if cursor.is_some() && offset >= results.len() {
        return Err(SearchFailure::Cursor(
            "token points past the end of the current result set".to_owned(),
        ));
    }
    let total = results.len();
    let end = offset.saturating_add(limit).min(total);
    let truncated = end < total;
    let results = results
        .into_iter()
        .skip(offset)
        .take(limit)
        .collect::<Vec<_>>();
    let status = if incomplete {
        "incomplete"
    } else if results.is_empty() {
        "no_match"
    } else {
        "ok"
    };

    Ok(RetrievalReport {
        query: query.to_owned(),
        revision,
        status,
        results,
        truncated,
        offset,
        cursor_fingerprint,
        emit_next_cursor,
        warnings,
    })
}

impl RetrievalReport {
    pub(crate) fn revision(&self) -> Option<&str> {
        self.revision.as_deref()
    }

    fn to_json(&self) -> Value {
        let next_cursor = if self.emit_next_cursor && self.truncated {
            Value::String(encode_cursor(
                self.offset.saturating_add(self.results.len()),
                self.cursor_fingerprint,
            ))
        } else {
            Value::Null
        };
        json!({
            "schema_version": SCHEMA_VERSION,
            "query": self.query,
            "revision": self.revision,
            "status": self.status,
            "results": self.results.iter().map(SearchItem::to_json).collect::<Vec<_>>(),
            "truncated": self.truncated,
            "next_cursor": next_cursor,
            "warnings": self.warnings,
        })
    }

    pub(crate) fn into_bounded_json(mut self) -> Result<String, String> {
        let mut json = serde_json::to_string(&self.to_json())
            .map_err(|error| format!("cannot serialize search report: {error}"))?;
        while json.len() > crate::semantic::MAX_SEMANTIC_BYTES && self.results.len() > 1 {
            self.results.pop();
            self.truncated = true;
            json = serde_json::to_string(&self.to_json())
                .map_err(|error| format!("cannot serialize search report: {error}"))?;
        }
        if json.len() > crate::semantic::MAX_SEMANTIC_BYTES {
            return Err(format!(
                "search report exceeds the {}-byte response limit",
                crate::semantic::MAX_SEMANTIC_BYTES
            ));
        }
        Ok(json)
    }
}

fn cursor_fingerprint(
    query: &str,
    revision: Option<&str>,
    limit: usize,
    results: &[SearchItem],
) -> u64 {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;

    let mut hash = OFFSET_BASIS;
    feed_cursor_field(&mut hash, b"scatto-search-cursor-v1");
    feed_cursor_field(&mut hash, query.as_bytes());
    feed_cursor_field(&mut hash, revision.unwrap_or("<no-project>").as_bytes());
    feed_cursor_field(&mut hash, VersionInfo::current().compiler.as_bytes());
    feed_cursor_field(
        &mut hash,
        &u64::try_from(limit).unwrap_or(u64::MAX).to_le_bytes(),
    );
    feed_cursor_field(
        &mut hash,
        &u64::try_from(results.len())
            .unwrap_or(u64::MAX)
            .to_le_bytes(),
    );
    for result in results {
        feed_cursor_field(&mut hash, result.id.as_bytes());
        feed_cursor_field(&mut hash, result.kind.as_bytes());
        feed_cursor_field(&mut hash, result.title.as_bytes());
        feed_cursor_field(&mut hash, result.summary.as_bytes());
        feed_cursor_field(&mut hash, result.source_ref.as_bytes());
        feed_cursor_field(&mut hash, result.version.as_bytes());
        feed_cursor_field(&mut hash, result.availability.as_bytes());
        feed_optional_cursor_field(&mut hash, result.signature.as_deref());
        feed_cursor_field(
            &mut hash,
            &u64::try_from(result.effects.len())
                .unwrap_or(u64::MAX)
                .to_le_bytes(),
        );
        for effect in &result.effects {
            feed_cursor_field(&mut hash, effect.as_bytes());
        }
        feed_optional_cursor_field(&mut hash, result.verified_fixture.as_deref());
        feed_cursor_field(&mut hash, &result.score.to_le_bytes());
    }
    hash
}

fn feed_cursor_field(hash: &mut u64, bytes: &[u8]) {
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    for byte in bytes.iter().copied().chain(std::iter::once(0xff)) {
        *hash ^= u64::from(byte);
        *hash = hash.wrapping_mul(PRIME);
    }
}

fn feed_optional_cursor_field(hash: &mut u64, value: Option<&str>) {
    match value {
        Some(value) => {
            feed_cursor_field(hash, &[1]);
            feed_cursor_field(hash, value.as_bytes());
        }
        None => feed_cursor_field(hash, &[0]),
    }
}

fn encode_cursor(offset: usize, context: u64) -> String {
    format!(
        "v1.{offset}.{fingerprint:016x}",
        fingerprint = cursor_token_fingerprint(offset, context)
    )
}

fn parse_cursor(cursor: &str, expected_fingerprint: u64) -> Result<usize, String> {
    if cursor.len() > 64 {
        return Err("token exceeds the 64-byte limit".to_owned());
    }
    let mut fields = cursor.split('.');
    if fields.next() != Some("v1") {
        return Err("unsupported token version".to_owned());
    }
    let offset = fields
        .next()
        .ok_or_else(|| "token is missing its offset".to_owned())?
        .parse::<usize>()
        .map_err(|_| "token offset is invalid".to_owned())?;
    if offset == 0 {
        return Err("token offset must be positive".to_owned());
    }
    let fingerprint = fields
        .next()
        .ok_or_else(|| "token is missing its context fingerprint".to_owned())?;
    if fields.next().is_some() {
        return Err("token has extra fields".to_owned());
    }
    let fingerprint = u64::from_str_radix(fingerprint, 16)
        .map_err(|_| "token context fingerprint is invalid".to_owned())?;
    if fingerprint != cursor_token_fingerprint(offset, expected_fingerprint) {
        return Err(
            "token does not match this query, limit, compiler version, or project revision"
                .to_owned(),
        );
    }
    Ok(offset)
}

fn cursor_token_fingerprint(offset: usize, context: u64) -> u64 {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = OFFSET_BASIS ^ context;
    for byte in u64::try_from(offset).unwrap_or(u64::MAX).to_le_bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

impl SearchItem {
    fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "kind": self.kind,
            "title": self.title,
            "summary": self.summary,
            "source_ref": self.source_ref,
            "version": self.version,
            "availability": self.availability,
            "signature": self.signature,
            "effects": self.effects,
            "verified_fixture": self.verified_fixture,
            "score": self.score,
        })
    }
}

fn current_workspace_api(root: Option<&Path>) -> WorkspaceApi {
    let root = if let Some(root) = root {
        root.to_path_buf()
    } else {
        match env::current_dir() {
            Ok(root) => root,
            Err(error) => {
                return WorkspaceApi::Failed {
                    revision: None,
                    warning: format!(
                        "workspace public API search is incomplete: cannot read current directory: {error}"
                    ),
                };
            }
        }
    };
    if !root.join(MANIFEST_FILE_NAME).is_file() {
        return WorkspaceApi::NoProject;
    }
    let project = match Project::open(&root) {
        Ok(project) => project,
        Err(error) => {
            return WorkspaceApi::Failed {
                revision: None,
                warning: format!("workspace public API search is incomplete: {error}"),
            };
        }
    };
    let documentation = match project.workspace_documentation() {
        Ok(documentation) => documentation,
        Err(error) => {
            return WorkspaceApi::Failed {
                revision: None,
                warning: format!("workspace public API search is incomplete: {error}"),
            };
        }
    };
    if !documentation.report().success() {
        return WorkspaceApi::Failed {
            revision: Some(documentation.report().revision().to_owned()),
            warning: format!(
                "workspace public APIs and symbols are omitted because the checked snapshot has {} error diagnostic(s)",
                documentation
                    .report()
                    .diagnostics()
                    .iter()
                    .filter(|diagnostic| diagnostic.severity == scatto_diagnostics::Severity::Error)
                    .count()
            ),
        };
    }
    let checked_revision = documentation.report().revision().to_owned();
    match documentation.into_apis() {
        Some((api, dependencies)) if api.revision == checked_revision => {
            WorkspaceApi::Ready(api, dependencies)
        }
        Some(_) => WorkspaceApi::Failed {
            revision: Some(checked_revision),
            warning: "workspace public APIs are omitted because their revision does not match the checked diagnostic snapshot".to_owned(),
        },
        None => WorkspaceApi::Failed {
            revision: Some(checked_revision),
            warning: "workspace public APIs are omitted because documentation produced no API index".to_owned(),
        },
    }
}

fn api_results(
    source: ApiSource<'_>,
    modules: &[PublicModule],
    query: &str,
    results: &mut Vec<SearchItem>,
) {
    for module in modules {
        for function in &module.functions {
            if let Some(result) = function_result(source, module, function, query) {
                results.push(result);
            }
        }
        for declaration in &module.types {
            if let Some(result) = type_result(source, module, declaration, query) {
                results.push(result);
            }
        }
    }
}

fn diagnostic_results(query: &str) -> Vec<SearchItem> {
    DIAGNOSTIC_REGISTRY
        .iter()
        .filter_map(|spec| {
            let code = spec.code.as_str();
            let keywords = ["diagnostic", "error", code];
            let details = [spec.expected_repair];
            let score =
                discovery::score_unified_fields(query, code, spec.condition, &keywords, &details);
            let score =
                add_summary_overlap_bonus(score, query, code, spec.condition, &keywords, &details);
            (score > 0).then(|| SearchItem {
                id: format!("diagnostic:{code}"),
                kind: "diagnostic",
                title: code.to_owned(),
                summary: spec.condition.to_owned(),
                source_ref:
                    "docs/02-types-and-checks.md#diagnostic-registry-initial-codes-reserved"
                        .to_owned(),
                version: VersionInfo::current().compiler.to_owned(),
                availability: "available".to_owned(),
                signature: None,
                effects: Vec::new(),
                verified_fixture: None,
                score,
            })
        })
        .collect()
}

fn recipe_results(query: &str) -> impl Iterator<Item = SearchItem> {
    recipes::verified_matches(query)
        .into_iter()
        .map(|(recipe, score)| SearchItem {
            id: format!("recipe:{}", recipe.id),
            kind: "recipe",
            title: recipe.title.to_owned(),
            summary: recipe.summary.to_owned(),
            source_ref: recipe.source_ref.to_owned(),
            version: VersionInfo::current().compiler.to_owned(),
            availability: "available".to_owned(),
            signature: None,
            effects: recipe
                .effects
                .iter()
                .map(|effect| (*effect).into())
                .collect(),
            verified_fixture: Some(recipe.verification_fixture().to_owned()),
            score,
        })
}

fn function_result(
    source: ApiSource<'_>,
    module: &PublicModule,
    function: &PublicFunction,
    query: &str,
) -> Option<SearchItem> {
    let title = format!("{}::{}", module.path, function.name);
    let fallback = format!(
        "Public function `{}` in module `{}`.",
        function.name, module.path
    );
    let summary = summary_text(function.docs.as_deref(), &fallback);
    let effects = function.effects.join(" ");
    let keywords = [source.package, module.path.as_str()];
    let details = [
        function.signature.as_str(),
        function.docs.as_deref().unwrap_or_default(),
        effects.as_str(),
    ];
    let score = discovery::score_unified_fields(query, &title, &summary, &keywords, &details);
    let score = add_summary_overlap_bonus(score, query, &title, &summary, &keywords, &details);
    (score > 0).then(|| SearchItem {
        id: function.id.clone(),
        kind: "api",
        title,
        summary,
        source_ref: source.reference(&function.source_path, function.line),
        version: source.version.to_owned(),
        availability: "available".to_owned(),
        signature: Some(function.signature.clone()),
        effects: function.effects.clone(),
        verified_fixture: None,
        score,
    })
}

fn type_result(
    source: ApiSource<'_>,
    module: &PublicModule,
    declaration: &PublicType,
    query: &str,
) -> Option<SearchItem> {
    let title = format!("{}::{}", module.path, declaration.name);
    let fallback = format!(
        "Public {} `{}` in module `{}`.",
        declaration.kind, declaration.name, module.path
    );
    let summary = summary_text(declaration.docs.as_deref(), &fallback);
    let keywords = [
        source.package,
        module.path.as_str(),
        declaration.kind.as_str(),
    ];
    let details = [
        declaration.signature.as_str(),
        declaration.docs.as_deref().unwrap_or_default(),
    ];
    let score = discovery::score_unified_fields(query, &title, &summary, &keywords, &details);
    let score = add_summary_overlap_bonus(score, query, &title, &summary, &keywords, &details);
    (score > 0).then(|| SearchItem {
        id: declaration.id.clone(),
        kind: "api",
        title,
        summary,
        source_ref: source.reference(&declaration.source_path, declaration.line),
        version: source.version.to_owned(),
        availability: "available".to_owned(),
        signature: Some(declaration.signature.clone()),
        effects: Vec::new(),
        verified_fixture: None,
        score,
    })
}

fn summary_text(docs: Option<&str>, fallback: &str) -> String {
    let Some(docs) = docs else {
        return fallback.to_owned();
    };
    let text = docs.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return fallback.to_owned();
    }
    let char_count = text.chars().count();
    if char_count <= 240 {
        text
    } else {
        let mut summary = text.chars().take(237).collect::<String>();
        summary.push_str("...");
        summary
    }
}

fn summary_overlap_bonus(query: &str, summary: &str, details: &[&str]) -> u32 {
    let query_terms = meaningful_query_terms(query);
    let summary_terms = relevance_terms(summary);
    let detail_terms = details
        .iter()
        .flat_map(|detail| relevance_terms(detail))
        .collect::<std::collections::BTreeSet<_>>();
    let summary_matches = query_terms
        .iter()
        .filter(|term| summary_terms.contains(*term))
        .count() as u32;
    let detail_matches = query_terms
        .iter()
        .filter(|term| detail_terms.contains(*term) && !summary_terms.contains(*term))
        .count() as u32;
    summary_matches
        .saturating_mul(8)
        .saturating_add(detail_matches.saturating_mul(6))
}

fn add_summary_overlap_bonus(
    score: u32,
    query: &str,
    title: &str,
    summary: &str,
    keywords: &[&str],
    details: &[&str],
) -> u32 {
    if !has_meaningful_overlap(query, &[title, summary], keywords, details) {
        0
    } else if score == 0 {
        score
    } else {
        score.saturating_add(summary_overlap_bonus(query, summary, details))
    }
}

fn has_meaningful_overlap(
    query: &str,
    primary_fields: &[&str],
    keywords: &[&str],
    details: &[&str],
) -> bool {
    let query_terms = meaningful_query_terms(query);
    let searchable_terms = primary_fields
        .iter()
        .chain(keywords.iter())
        .chain(details.iter())
        .flat_map(|field| relevance_terms(field))
        .collect::<std::collections::BTreeSet<_>>();
    query_terms
        .iter()
        .any(|term| searchable_terms.contains(term))
}

fn meaningful_query_terms(query: &str) -> std::collections::BTreeSet<String> {
    relevance_terms(query)
        .into_iter()
        .filter(|term| !SEARCH_STOP_WORDS.contains(&term.as_str()))
        .collect::<std::collections::BTreeSet<_>>()
}

fn relevance_terms(value: &str) -> std::collections::BTreeSet<String> {
    let mut normalized = String::with_capacity(value.len());
    let mut separator = false;
    for character in value.chars().flat_map(char::to_lowercase) {
        if character.is_alphanumeric() || character == '_' || character == '-' {
            if separator && !normalized.is_empty() {
                normalized.push(' ');
            }
            normalized.push(character);
            separator = false;
        } else {
            separator = true;
        }
    }
    normalized
        .split_whitespace()
        .filter(|term| !term.is_empty())
        .map(str::to_owned)
        .collect()
}

fn write_human(
    results: &[SearchItem],
    truncated: bool,
    warnings: &[String],
    output: &mut impl Write,
) -> io::Result<()> {
    writeln!(
        output,
        "search: {} result(s){}",
        results.len(),
        if truncated { " (truncated)" } else { "" }
    )?;
    for result in results {
        writeln!(output, "{} [{}]", terminal_safe(&result.title), result.kind)?;
        writeln!(output, "  {}", terminal_safe(&result.summary))?;
        writeln!(output, "  {}", terminal_safe(&result.source_ref))?;
        if result.kind == "recipe"
            && let Some(next) = result.next_read_only_command()
        {
            writeln!(output, "  next: {}", terminal_safe(&next))?;
        }
    }
    for warning in warnings {
        writeln!(output, "warning: {}", terminal_safe(warning))?;
    }
    Ok(())
}

fn write_ask_answer(report: &RetrievalReport, output: &mut impl Write) -> io::Result<()> {
    if report.results.is_empty() {
        writeln!(output, "ask: no verified answer")?;
        writeln!(output, "status: {}", report.status)?;
        writeln!(output, "related matches: none")?;
        writeln!(
            output,
            "No verified local command, public API, diagnostic or recipe matched."
        )?;
    } else {
        writeln!(output, "ask: verified local evidence")?;
        writeln!(output, "status: {}", report.status)?;
        writeln!(output, "matches:")?;
        for (index, result) in report.results.iter().enumerate() {
            writeln!(
                output,
                "{}. [{}] {}",
                index + 1,
                result.kind,
                terminal_safe(&result.title)
            )?;
            writeln!(output, "   summary: {}", terminal_safe(&result.summary))?;
            writeln!(output, "   source: {}", terminal_safe(&result.source_ref))?;
            if let Some(fixture) = &result.verified_fixture {
                writeln!(output, "   verified by: {}", terminal_safe(fixture))?;
            }
            if let Some(next) = result.next_read_only_command() {
                writeln!(output, "   next: {}", terminal_safe(&next))?;
            }
        }
        if report.truncated {
            writeln!(
                output,
                "note: additional verified matches are omitted from this answer"
            )?;
        }
    }
    if !report.warnings.is_empty() {
        writeln!(output, "warnings:")?;
        for warning in &report.warnings {
            writeln!(output, "- {}", terminal_safe(warning))?;
        }
    }
    Ok(())
}

impl SearchItem {
    fn next_read_only_command(&self) -> Option<String> {
        match self.kind {
            "command" => Some(format!(
                "scatto schema {}",
                self.title.strip_prefix("scatto ").unwrap_or(&self.title)
            )),
            "api" => Some(format!("scatto inspect {}", self.id)),
            "diagnostic" => Some(format!("scatto explain {}", self.title)),
            "recipe" => self
                .id
                .strip_prefix("recipe:")
                .map(|id| format!("scatto recipes show {id}")),
            _ => None,
        }
    }
}

fn terminal_safe(value: &str) -> String {
    value
        .chars()
        .flat_map(char::escape_default)
        .collect::<String>()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_is_one_line_and_bounded() {
        assert_eq!(
            summary_text(Some("first\n  second"), "fallback"),
            "first second"
        );
        let long = "é".repeat(241);
        let summary = summary_text(Some(&long), "fallback");
        assert_eq!(summary.chars().count(), 240);
        assert!(summary.ends_with("..."));
    }

    #[test]
    fn terminal_output_escapes_control_characters() {
        assert_eq!(terminal_safe("line\n\u{1b}[31m"), "line\\n\\u{1b}[31m");
    }

    #[test]
    fn summary_overlap_prioritizes_attached_repair_details() {
        assert_eq!(
            summary_overlap_bonus(
                "match missing patterns add the missing case",
                "nonexhaustive match",
                &["add missing patterns"],
            ),
            26,
        );
        assert_eq!(
            summary_overlap_bonus(
                "find usages of a public symbol",
                "",
                &["show checked usages"]
            ),
            6,
        );
    }

    #[test]
    fn cursor_context_changes_when_the_ranked_catalog_changes() {
        let item = |summary: &str| SearchItem {
            id: "cli:build".to_owned(),
            kind: "command",
            title: "scatto build".to_owned(),
            summary: summary.to_owned(),
            source_ref: "cli:build".to_owned(),
            version: VersionInfo::current().compiler.to_owned(),
            availability: "available".to_owned(),
            signature: Some("scatto build".to_owned()),
            effects: Vec::new(),
            verified_fixture: None,
            score: 12,
        };
        let first = item("Build a checked project.");
        let rebuilt = item("Build and link a checked project.");
        let first_fingerprint = cursor_fingerprint("build", None, 10, &[first]);
        let rebuilt_fingerprint = cursor_fingerprint("build", None, 10, &[rebuilt]);
        assert_ne!(first_fingerprint, rebuilt_fingerprint);
    }

    #[test]
    fn diagnostic_results_cover_the_shared_registry() {
        let results = diagnostic_results("diagnostic");
        assert_eq!(results.len(), DIAGNOSTIC_REGISTRY.len());

        for spec in DIAGNOSTIC_REGISTRY {
            let code = spec.code.as_str();
            let result = results
                .iter()
                .find(|result| result.id == format!("diagnostic:{code}"))
                .unwrap_or_else(|| panic!("missing search result for {code}"));
            assert_eq!(result.title, code);
            assert_eq!(result.summary, spec.condition);
            assert_eq!(result.kind, "diagnostic");
            assert_eq!(result.availability, "available");
            assert_eq!(
                result.source_ref,
                "docs/02-types-and-checks.md#diagnostic-registry-initial-codes-reserved"
            );
            assert!(result.signature.is_none());
            assert!(result.effects.is_empty());
            assert!(result.verified_fixture.is_none());
            assert_eq!(result.version, VersionInfo::current().compiler);
        }
    }

    #[test]
    fn bounded_json_trims_results_instead_of_emitting_oversized_json() {
        let results = (0..50)
            .map(|index| SearchItem {
                id: format!("cli:{index}"),
                kind: "command",
                title: format!("scatto command {index}"),
                summary: "x".repeat(2_000),
                source_ref: format!("cli:{index}"),
                version: VersionInfo::current().compiler.to_owned(),
                availability: "available".to_owned(),
                signature: None,
                effects: Vec::new(),
                verified_fixture: None,
                score: 1,
            })
            .collect();
        let report = RetrievalReport {
            query: "command".to_owned(),
            revision: None,
            status: "ok",
            results,
            truncated: false,
            offset: 0,
            cursor_fingerprint: 0,
            emit_next_cursor: false,
            warnings: Vec::new(),
        };

        let json = report.into_bounded_json().unwrap();
        assert!(json.len() <= crate::semantic::MAX_SEMANTIC_BYTES);
        let value: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["truncated"], true);
        let results = value["results"].as_array().unwrap();
        assert!(!results.is_empty());
        assert!(results.len() < 50);
    }

    #[test]
    fn bounded_json_rejects_a_page_when_the_first_result_cannot_fit() {
        let report = RetrievalReport {
            query: "ledger".to_owned(),
            revision: Some("revision".to_owned()),
            status: "ok",
            results: vec![SearchItem {
                id: "math::math.lib::fn::ledger".to_owned(),
                kind: "api",
                title: "math.lib::ledger".to_owned(),
                summary: "Read a ledger.".to_owned(),
                source_ref: "package:scatto-labs/math@0.2.3/src/lib.sctt:2".to_owned(),
                version: "0.2.3".to_owned(),
                availability: "available".to_owned(),
                signature: Some("x".repeat(crate::semantic::MAX_SEMANTIC_BYTES)),
                effects: Vec::new(),
                verified_fixture: None,
                score: 160,
            }],
            truncated: false,
            offset: 0,
            cursor_fingerprint: 0,
            emit_next_cursor: false,
            warnings: Vec::new(),
        };
        assert_eq!(
            report.into_bounded_json().unwrap_err(),
            "search report exceeds the 65536-byte response limit"
        );
    }

    #[test]
    fn bounded_ask_truncates_and_preserves_a_truthful_status() {
        let mut report = RetrievalReport {
            query: "command".to_owned(),
            revision: Some("revision".to_owned()),
            status: "ok",
            results: diagnostic_results("E2017"),
            truncated: false,
            offset: 0,
            cursor_fingerprint: 0,
            emit_next_cursor: false,
            warnings: vec!["local warning".to_owned()],
        };
        let mut oversized = diagnostic_results("E6003").remove(0);
        oversized.summary = "\u{1b}".repeat(crate::semantic::MAX_SEMANTIC_BYTES);
        report.results.push(oversized);
        let value = bounded_ask_answer(report).unwrap();
        assert_eq!(value["status"], "ok");
        assert_eq!(value["truncated"], true);
        let answer = value["answer"].as_str().unwrap();
        assert!(answer.contains("E2017"));
        assert!(!answer.contains("E6003"));
        assert!(answer.contains("local warning"));
        assert!(serde_json::to_vec(&value).unwrap().len() <= crate::semantic::MAX_SEMANTIC_BYTES);
    }
}
