use std::error::Error;
use std::fmt;

use serde::Serialize;
use serde::ser::Serializer;

pub const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DiagnosticCode {
    E0001,
    E0002,
    E0003,
    E0004,
    E1001,
    E1002,
    E1003,
    E1004,
    E2001,
    E2002,
    E2003,
    E2004,
    E2005,
    E2006,
    E2007,
    E2008,
    E2010,
    E2011,
    E2012,
    E2013,
    E2014,
    E2015,
    E2016,
    E2017,
    E2018,
    E2020,
    E2021,
    E2031,
    E3001,
    E3002,
    E4001,
    E4002,
    E4003,
    E5001,
    E5002,
    E5003,
    E6001,
    E6002,
    E6003,
    E6004,
    E7001,
    E8001,
    E8002,
    E8003,
    E8004,
    E8005,
    E9001,
}

impl DiagnosticCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::E0001 => "E0001",
            Self::E0002 => "E0002",
            Self::E0003 => "E0003",
            Self::E0004 => "E0004",
            Self::E1001 => "E1001",
            Self::E1002 => "E1002",
            Self::E1003 => "E1003",
            Self::E1004 => "E1004",
            Self::E2001 => "E2001",
            Self::E2002 => "E2002",
            Self::E2003 => "E2003",
            Self::E2004 => "E2004",
            Self::E2005 => "E2005",
            Self::E2006 => "E2006",
            Self::E2007 => "E2007",
            Self::E2008 => "E2008",
            Self::E2010 => "E2010",
            Self::E2011 => "E2011",
            Self::E2012 => "E2012",
            Self::E2013 => "E2013",
            Self::E2014 => "E2014",
            Self::E2015 => "E2015",
            Self::E2016 => "E2016",
            Self::E2017 => "E2017",
            Self::E2018 => "E2018",
            Self::E2020 => "E2020",
            Self::E2021 => "E2021",
            Self::E2031 => "E2031",
            Self::E3001 => "E3001",
            Self::E3002 => "E3002",
            Self::E4001 => "E4001",
            Self::E4002 => "E4002",
            Self::E4003 => "E4003",
            Self::E5001 => "E5001",
            Self::E5002 => "E5002",
            Self::E5003 => "E5003",
            Self::E6001 => "E6001",
            Self::E6002 => "E6002",
            Self::E6003 => "E6003",
            Self::E6004 => "E6004",
            Self::E7001 => "E7001",
            Self::E8001 => "E8001",
            Self::E8002 => "E8002",
            Self::E8003 => "E8003",
            Self::E8004 => "E8004",
            Self::E8005 => "E8005",
            Self::E9001 => "E9001",
        }
    }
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
        for path in ["", "/abs.scatto", "../main.scatto", "src\\main.scatto"] {
            assert!(matches!(
                Span::new(path, 0, 0),
                Err(DiagnosticError::InvalidPath(_))
            ));
        }
        assert!(matches!(
            Span::new("src/main.scatto", 2, 1),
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
                Some(span("src/z.scatto", 0, 1)),
            ),
            Diagnostic::error(
                DiagnosticCode::E1001,
                "first",
                Some(span("src/a.scatto", 4, 5)),
            ),
            Diagnostic::error(
                DiagnosticCode::E0001,
                "same location",
                Some(span("src/a.scatto", 4, 5)),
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
        let primary_span = span("src/main.scatto", 0, 3);
        let diagnostic = Diagnostic {
            code: DiagnosticCode::E0002,
            severity: Severity::Error,
            message: "expected `{`".to_owned(),
            primary: Some(primary_span),
            expected: Some("{".to_owned()),
            actual: Some("end of file".to_owned()),
            related: vec![RelatedDiagnostic {
                span: span("src/main.scatto", 2, 3),
                message: "while parsing this block".to_owned(),
            }],
            fixes: vec![Fix {
                applicability: FixApplicability::Safe,
                edits: vec![TextEdit {
                    span: span("src/main.scatto", 3, 3),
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
                Some(span("src/main.scatto", 1, 1)),
            )],
        )
        .unwrap();

        assert_eq!(
            report.render_human(),
            "error[E0001]: invalid UTF-8\n  --> src/main.scatto:bytes 1..1\n"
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
}
