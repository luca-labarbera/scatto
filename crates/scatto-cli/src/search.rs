use std::env;
use std::io::{self, Write};
use std::path::Path;

use scatto_build::{MANIFEST_FILE_NAME, Project, PublicApi, PublicFunction, PublicType};
use scatto_diagnostics::DIAGNOSTIC_REGISTRY;
use serde_json::{Value, json};

use crate::{EXIT_INTERNAL, EXIT_USAGE, VersionInfo, discovery};

const SCHEMA_VERSION: u32 = 1;
const ASK_RESULT_LIMIT: usize = 5;
const SEARCH_STOP_WORDS: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "before", "by", "for", "from", "in", "into", "is",
    "it", "of", "on", "or", "the", "this", "to", "with",
];

const RECIPES_WARNING: &str = "recipes are omitted: local recipe notes are illustrative or migration guidance, not verified task recipes";
const NO_PROJECT_WARNING: &str = "workspace public APIs and symbols are omitted because the current directory is not a Scatto project root";
const PUBLIC_SCOPE_WARNING: &str = "workspace search covers local public API declarations and their attached docs; private symbols and standalone Markdown are omitted";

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
    Ready(PublicApi),
}

pub(crate) struct RetrievalReport {
    query: String,
    revision: Option<String>,
    status: &'static str,
    results: Vec<SearchItem>,
    truncated: bool,
    warnings: Vec<String>,
}

pub(crate) fn run(
    query: Option<&str>,
    json_output: bool,
    limit: u8,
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

    let report = match retrieve(&query, usize::from(limit)) {
        Ok(report) => report,
        Err(error) => {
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

fn retrieve(query: &str, limit: usize) -> Result<RetrievalReport, String> {
    retrieve_at(query, limit, None)
}

pub(crate) fn retrieve_at(
    query: &str,
    limit: usize,
    root: Option<&Path>,
) -> Result<RetrievalReport, String> {
    let command_hits = discovery::unified_command_hits(query)?;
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

    let workspace = current_workspace_api(root);
    let mut revision = None;
    let mut warnings = vec![RECIPES_WARNING.to_owned()];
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
        WorkspaceApi::Ready(api) => {
            revision = Some(api.revision.clone());
            warnings.push(PUBLIC_SCOPE_WARNING.to_owned());
            results.extend(api_results(&api, query));
        }
    }

    results.sort_by(|left, right| {
        right
            .score
            .cmp(&left.score)
            .then_with(|| left.id.cmp(&right.id))
    });
    let truncated = results.len() > limit;
    results.truncate(limit);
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
        warnings,
    })
}

impl RetrievalReport {
    pub(crate) fn revision(&self) -> Option<&str> {
        self.revision.as_deref()
    }

    fn to_json(&self) -> Value {
        json!({
            "schema_version": SCHEMA_VERSION,
            "query": self.query,
            "revision": self.revision,
            "status": self.status,
            "results": self.results.iter().map(SearchItem::to_json).collect::<Vec<_>>(),
            "truncated": self.truncated,
            "next_cursor": Value::Null,
            "warnings": self.warnings,
        })
    }

    pub(crate) fn into_bounded_json(mut self) -> Result<String, String> {
        let mut json = serde_json::to_string(&self.to_json())
            .map_err(|error| format!("cannot serialize search report: {error}"))?;
        while json.len() > crate::semantic::MAX_SEMANTIC_BYTES && !self.results.is_empty() {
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
    let documentation = match project.documentation() {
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
    match documentation.api() {
        Some(api) if api.revision == documentation.report().revision() => {
            WorkspaceApi::Ready(api.clone())
        }
        Some(_) => WorkspaceApi::Failed {
            revision: Some(documentation.report().revision().to_owned()),
            warning: "workspace public APIs are omitted because their revision does not match the checked diagnostic snapshot".to_owned(),
        },
        None => WorkspaceApi::Failed {
            revision: Some(documentation.report().revision().to_owned()),
            warning: "workspace public APIs are omitted because documentation produced no API index".to_owned(),
        },
    }
}

fn api_results(api: &PublicApi, query: &str) -> Vec<SearchItem> {
    let mut results = Vec::new();
    for module in &api.modules {
        for function in &module.functions {
            if let Some(result) = function_result(api, module, function, query) {
                results.push(result);
            }
        }
        for declaration in &module.types {
            if let Some(result) = type_result(api, module, declaration, query) {
                results.push(result);
            }
        }
    }
    results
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

fn function_result(
    api: &PublicApi,
    module: &scatto_build::PublicModule,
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
    let keywords = [api.package.as_str(), module.path.as_str()];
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
        source_ref: source_ref(&function.source_path, function.line),
        version: api.version.clone(),
        availability: "available".to_owned(),
        signature: Some(function.signature.clone()),
        effects: function.effects.clone(),
        verified_fixture: None,
        score,
    })
}

fn type_result(
    api: &PublicApi,
    module: &scatto_build::PublicModule,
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
        api.package.as_str(),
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
        source_ref: source_ref(&declaration.source_path, declaration.line),
        version: api.version.clone(),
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
        .saturating_add(detail_matches.saturating_mul(4))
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

fn source_ref(path: &str, line: usize) -> String {
    format!("{path}:{line}")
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
            "No verified local command, public API or diagnostic matched."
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
}
