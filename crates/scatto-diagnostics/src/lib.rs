use std::error::Error;
use std::fmt;

use serde::Serialize;
use serde::ser::Serializer;

pub const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiagnosticSpec {
    pub code: DiagnosticCode,
    pub condition: &'static str,
    pub expected_repair: &'static str,
}

macro_rules! diagnostic_registry {
    ($($variant:ident => ($condition:literal, $repair:literal $(,)?),)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum DiagnosticCode {
            $($variant,)*
        }

        pub const DIAGNOSTIC_REGISTRY: &[DiagnosticSpec] = &[
            $(DiagnosticSpec {
                code: DiagnosticCode::$variant,
                condition: $condition,
                expected_repair: $repair,
            },)*
        ];

        impl DiagnosticCode {
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => stringify!($variant),)*
                }
            }

            pub fn from_code(code: &str) -> Option<Self> {
                DIAGNOSTIC_REGISTRY
                    .iter()
                    .find(|spec| spec.code.as_str() == code)
                    .map(|spec| spec.code)
            }

            pub fn spec(self) -> Option<&'static DiagnosticSpec> {
                DIAGNOSTIC_REGISTRY
                    .iter()
                    .find(|spec| spec.code == self)
            }
        }
    };
}

diagnostic_registry! {
    E0001 => ("invalid UTF-8/token", "replace invalid input"),
    E0002 => ("parse error", "insert expected token"),
    E0003 => (
        "unsupported staged feature",
        "remove or enable supported compiler phase",
    ),
    E0004 => ("analysis resource limit", "simplify input"),
    E1001 => ("unresolved name", "import/declare"),
    E1002 => ("duplicate declaration/shadow", "rename"),
    E1003 => ("private access", "use public API"),
    E1004 => ("module cycle", "split shared module"),
    E2001 => ("type mismatch", "explicit conversion or correct value"),
    E2002 => ("type inference ambiguous", "annotate"),
    E2003 => ("non-Bool condition", "compare explicitly"),
    E2004 => (
        "invalid numeric literal/conversion",
        "correct type/value",
    ),
    E2005 => ("invalid field/variant", "inspect declaration"),
    E2006 => ("wrong argument count", "inspect signature"),
    E2007 => ("illegal recursive layout", "use supported indirection"),
    E2008 => ("immutable assignment", "let mut or refactor"),
    E2010 => ("nonexhaustive match", "add missing patterns"),
    E2011 => ("unreachable pattern", "remove/reorder"),
    E2012 => ("missing return", "return on all paths"),
    E2013 => ("unused local/import", "use or explicit ignore"),
    E2014 => ("discarded value/result", "handle or bind"),
    E2015 => ("unreachable statement", "remove"),
    E2016 => ("illegal break/continue", "move inside loop"),
    E2017 => ("`?` error type mismatch", "explicitly map error"),
    E2018 => ("invalid pattern", "fix pattern"),
    E2020 => ("generic limit", "refactor instantiation"),
    E2021 => ("unsatisfied capability", "constrain type"),
    E2031 => ("unproven refinement", "checked construction"),
    E3001 => ("undeclared effect", "change contract or refactor"),
    E3002 => (
        "permission denied",
        "explicitly configure allowed operation",
    ),
    E4001 => (
        "resource copied/used after consume",
        "move ownership",
    ),
    E4002 => (
        "resource not discharged",
        "use/close on all paths",
    ),
    E4003 => (
        "invalid resource escape",
        "return explicitly or close",
    ),
    E5001 => ("typed hole", "implement required expression"),
    E5002 => ("task lost/not joined", "await or use scope"),
    E5003 => (
        "`await` outside async function",
        "make the enclosing function `async fn`",
    ),
    E6001 => ("missing/invalid package", "resolve explicitly"),
    E6002 => ("lock mismatch/hash failure", "update or restore"),
    E6003 => (
        "missing/invalid executable entry",
        "define one parameterless `fn main() -> Unit` in `src/main.sctt`",
    ),
    E6004 => (
        "invalid test function",
        "use a parameterless `test_*() -> Unit` function in `tests/`",
    ),
    E7001 => ("unsafe migration gap", "review source semantics"),
    E8001 => (
        "value is not transferable to another managed worker",
        "use a transferable value or keep it on the current worker",
    ),
    E8002 => (
        "value cannot be shared across managed workers",
        "remove the shared capture or use an approved shared value",
    ),
    E8003 => (
        "non-migratable value is live across a suspension point",
        "shorten the lifetime or use a reviewed suspension-safe adapter",
    ),
    E8004 => (
        "parallel callback has an invalid effect or shape",
        "use a noncapturing pure callback with the required arity",
    ),
    E8005 => (
        "function-value or closure form is unsupported at this stage",
        "use a named function or the documented replacement",
    ),
    E9001 => (
        "internal compiler failure",
        "report reproducible fixture",
    ),
}

impl fmt::Display for DiagnosticCode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl Serialize for DiagnosticCode {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
    Info,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, PartialOrd, Ord)]
pub struct Span {
    path: String,
    start_byte: usize,
    end_byte: usize,
}

impl Span {
    pub fn new(
        path: impl Into<String>,
        start_byte: usize,
        end_byte: usize,
    ) -> Result<Self, DiagnosticError> {
        let path = path.into();
        validate_span_path(&path)?;
        if start_byte > end_byte {
            return Err(DiagnosticError::ReversedSpan {
                start: start_byte,
                end: end_byte,
            });
        }
        Ok(Self {
            path,
            start_byte,
            end_byte,
        })
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub const fn start_byte(&self) -> usize {
        self.start_byte
    }

    pub const fn end_byte(&self) -> usize {
        self.end_byte
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RelatedDiagnostic {
    pub span: Span,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FixApplicability {
    Safe,
    Review,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TextEdit {
    pub span: Span,
    pub source_hash: String,
    pub replacement: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Fix {
    pub applicability: FixApplicability,
    pub edits: Vec<TextEdit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Diagnostic {
    pub code: DiagnosticCode,
    pub severity: Severity,
    pub message: String,
    pub primary: Option<Span>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actual: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub related: Vec<RelatedDiagnostic>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fixes: Vec<Fix>,
}

impl Diagnostic {
    pub fn new(
        code: DiagnosticCode,
        severity: Severity,
        message: impl Into<String>,
        primary: Option<Span>,
    ) -> Self {
        Self {
            code,
            severity,
            message: message.into(),
            primary,
            expected: None,
            actual: None,
            related: Vec::new(),
            fixes: Vec::new(),
        }
    }

    pub fn error(code: DiagnosticCode, message: impl Into<String>, primary: Option<Span>) -> Self {
        Self::new(code, Severity::Error, message, primary)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DiagnosticReport {
    schema_version: u32,
    revision: String,
    success: bool,
    diagnostics: Vec<Diagnostic>,
}

impl DiagnosticReport {
    pub fn new(
        revision: impl Into<String>,
        mut diagnostics: Vec<Diagnostic>,
    ) -> Result<Self, DiagnosticError> {
        let revision = revision.into();
        if revision.is_empty() {
            return Err(DiagnosticError::EmptyRevision);
        }
        diagnostics.sort_by(diagnostic_sort_key);
        let success = !diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error);

        Ok(Self {
            schema_version: SCHEMA_VERSION,
            revision,
            success,
            diagnostics,
        })
    }

    pub const fn schema_version(&self) -> u32 {
        self.schema_version
    }

    pub fn revision(&self) -> &str {
        &self.revision
    }

    pub const fn success(&self) -> bool {
        self.success
    }

    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }

    pub fn to_json_value(&self) -> Result<serde_json::Value, serde_json::Error> {
        serde_json::to_value(self)
    }

    pub fn render_human(&self) -> String {
        let mut output = String::new();
        for diagnostic in &self.diagnostics {
            use fmt::Write as _;

            let severity = match diagnostic.severity {
                Severity::Error => "error",
                Severity::Warning => "warning",
                Severity::Info => "info",
            };
            let _ = writeln!(
                output,
                "{severity}[{}]: {}",
                diagnostic.code, diagnostic.message
            );
            if let Some(span) = &diagnostic.primary {
                let _ = writeln!(
                    output,
                    "  --> {}:bytes {}..{}",
                    span.path, span.start_byte, span.end_byte
                );
            }
            if let Some(expected) = &diagnostic.expected {
                let _ = writeln!(output, "  expected: {expected}");
            }
            if let Some(actual) = &diagnostic.actual {
                let _ = writeln!(output, "  actual: {actual}");
            }
            for related in &diagnostic.related {
                let _ = writeln!(
                    output,
                    "  related: {}:bytes {}..{}: {}",
                    related.span.path,
                    related.span.start_byte,
                    related.span.end_byte,
                    related.message
                );
            }
        }
        output
    }
}

#[derive(Debug)]
pub enum DiagnosticError {
    EmptyRevision,
    InvalidPath(String),
    ReversedSpan { start: usize, end: usize },
}

impl fmt::Display for DiagnosticError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyRevision => formatter.write_str("diagnostic revision cannot be empty"),
            Self::InvalidPath(path) => write!(
                formatter,
                "diagnostic span path must be relative, normalized and use forward slashes: {path}"
            ),
            Self::ReversedSpan { start, end } => {
                write!(formatter, "diagnostic span start {start} exceeds end {end}")
            }
        }
    }
}

impl Error for DiagnosticError {}

fn validate_span_path(path: &str) -> Result<(), DiagnosticError> {
    if path.is_empty()
        || path.starts_with('/')
        || path.contains('\\')
        || path
            .split('/')
            .any(|segment| segment.is_empty() || segment == "." || segment == "..")
    {
        Err(DiagnosticError::InvalidPath(path.to_owned()))
    } else {
        Ok(())
    }
}

fn diagnostic_sort_key(left: &Diagnostic, right: &Diagnostic) -> std::cmp::Ordering {
    fn key(diagnostic: &Diagnostic) -> (&str, usize, usize, &'static str) {
        match &diagnostic.primary {
            Some(span) => (
                &span.path,
                span.start_byte,
                span.end_byte,
                diagnostic.code.as_str(),
            ),
            None => ("", 0, 0, diagnostic.code.as_str()),
        }
    }

    key(left).cmp(&key(right))
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    fn span(path: &str, start: usize, end: usize) -> Span {
        Span::new(path, start, end).unwrap()
    }

    #[test]
    fn spans_reject_invalid_paths_and_reversed_ranges() {
        for path in ["", "/abs.sctt", "../main.sctt", "src\\main.sctt"] {
            assert!(matches!(
                Span::new(path, 0, 0),
                Err(DiagnosticError::InvalidPath(_))
            ));
        }
        assert!(matches!(
            Span::new("src/main.sctt", 2, 1),
            Err(DiagnosticError::ReversedSpan { start: 2, end: 1 })
        ));
    }

    #[test]
    fn reports_sort_and_compute_success() {
        let diagnostics = vec![
            Diagnostic::new(
                DiagnosticCode::E2010,
                Severity::Warning,
                "later",
                Some(span("src/z.sctt", 0, 1)),
            ),
            Diagnostic::error(
                DiagnosticCode::E1001,
                "first",
                Some(span("src/a.sctt", 4, 5)),
            ),
            Diagnostic::error(
                DiagnosticCode::E0001,
                "same location",
                Some(span("src/a.sctt", 4, 5)),
            ),
            Diagnostic::new(DiagnosticCode::E9001, Severity::Warning, "global", None),
        ];
        let report = DiagnosticReport::new("revision", diagnostics).unwrap();

        assert!(!report.success());
        assert_eq!(
            report
                .diagnostics()
                .iter()
                .map(|diagnostic| diagnostic.message.as_str())
                .collect::<Vec<_>>(),
            ["global", "same location", "first", "later"]
        );
    }

    #[test]
    fn serialization_matches_the_checked_in_schema() {
        let schema_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../schemas/diagnostics.schema.json");
        let schema: Value = serde_json::from_slice(&std::fs::read(schema_path).unwrap()).unwrap();
        let validator = jsonschema::validator_for(&schema).unwrap();
        let primary_span = span("src/main.sctt", 0, 3);
        let diagnostic = Diagnostic {
            code: DiagnosticCode::E0002,
            severity: Severity::Error,
            message: "expected `{`".to_owned(),
            primary: Some(primary_span),
            expected: Some("{".to_owned()),
            actual: Some("end of file".to_owned()),
            related: vec![RelatedDiagnostic {
                span: span("src/main.sctt", 2, 3),
                message: "while parsing this block".to_owned(),
            }],
            fixes: vec![Fix {
                applicability: FixApplicability::Safe,
                edits: vec![TextEdit {
                    span: span("src/main.sctt", 3, 3),
                    source_hash: "0123456789abcdef".to_owned(),
                    replacement: "{".to_owned(),
                }],
            }],
        };
        let report = DiagnosticReport::new("revision", vec![diagnostic]).unwrap();
        let value = report.to_json_value().unwrap();

        validator.validate(&value).unwrap();

        let mut invalid = value;
        invalid["diagnostics"][0]["unexpected"] = Value::Bool(true);
        assert!(!validator.is_valid(&invalid));
    }

    #[test]
    fn human_rendering_is_stable_and_actionable() {
        let report = DiagnosticReport::new(
            "revision",
            vec![Diagnostic::error(
                DiagnosticCode::E0001,
                "invalid UTF-8",
                Some(span("src/main.sctt", 1, 1)),
            )],
        )
        .unwrap();

        assert_eq!(
            report.render_human(),
            "error[E0001]: invalid UTF-8\n  --> src/main.sctt:bytes 1..1\n"
        );
    }

    #[test]
    fn reserved_concurrency_codes_are_stable_and_distinct() {
        let reserved = [
            DiagnosticCode::E8001,
            DiagnosticCode::E8002,
            DiagnosticCode::E8003,
            DiagnosticCode::E8004,
            DiagnosticCode::E8005,
        ];
        let names = reserved.map(DiagnosticCode::as_str);

        assert_eq!(names, ["E8001", "E8002", "E8003", "E8004", "E8005"]);
        assert_ne!(DiagnosticCode::E5003, DiagnosticCode::E8001);
    }

    #[test]
    fn registry_matches_the_normative_diagnostic_table_exactly() {
        let documentation = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../docs/02-types-and-checks.md"),
        )
        .unwrap();
        let start = documentation
            .find("## Diagnostic registry (initial codes reserved)")
            .expect("diagnostic registry section must exist");
        let documented = documentation[start..]
            .lines()
            .skip_while(|line| !line.starts_with("| E"))
            .take_while(|line| line.starts_with("| E"))
            .map(|line| {
                let columns = line.split('|').map(str::trim).collect::<Vec<_>>();
                assert_eq!(columns.len(), 5, "malformed registry row: {line}");
                (columns[1], columns[2], columns[3])
            })
            .collect::<Vec<_>>();
        let runtime = DIAGNOSTIC_REGISTRY
            .iter()
            .map(|spec| (spec.code.as_str(), spec.condition, spec.expected_repair))
            .collect::<Vec<_>>();

        assert_eq!(runtime, documented);
    }

    #[test]
    fn registry_parses_only_registered_codes() {
        assert_eq!(
            DiagnosticCode::from_code("E2017"),
            Some(DiagnosticCode::E2017)
        );
        assert_eq!(
            DiagnosticCode::E2017.spec().map(|spec| spec.condition),
            Some("`?` error type mismatch")
        );
        assert_eq!(DiagnosticCode::from_code("e2017"), None);
        assert_eq!(DiagnosticCode::from_code("E9999"), None);
    }
}
