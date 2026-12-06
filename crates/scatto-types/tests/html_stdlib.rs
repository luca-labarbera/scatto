use scatto_diagnostics::{DiagnosticCode, Severity};
use scatto_hir::{ModuleSource, analyze};
use scatto_types::{CheckResult, check};

fn check_one(source: &str) -> CheckResult {
    check(&analyze([ModuleSource::new("src/main.sctt", source)]))
}

fn errors(source: &str) -> Vec<DiagnosticCode> {
    check_one(source)
        .diagnostics
        .into_iter()
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .map(|diagnostic| diagnostic.code)
        .collect()
}

#[test]
fn html_builtins_have_typed_pure_signatures() {
    let result = check_one(
        "import std.html as html\n\
         fn parse(source: String) -> Result<HtmlDocument, HtmlError> {\n\
             return html.parse(source)\n\
         }\n\
         fn select(document: HtmlDocument, selector: String) -> Result<Array<HtmlNode>, HtmlError> {\n\
             return html.select(document, selector)\n\
         }\n\
         fn text(node: HtmlNode) -> Result<String, HtmlError> {\n\
             return html.text(node)\n\
         }\n\
         fn attribute(node: HtmlNode, name: String) -> Option<String> {\n\
             return html.attribute(node, name)\n\
         }\n",
    );
    assert!(
        result
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.severity != Severity::Error),
        "unexpected diagnostics: {:?}",
        result.diagnostics
    );
    assert!(result.program.is_some());
}

#[test]
fn html_error_is_closed_and_invalid_selector_carries_an_integer_offset() {
    let complete = "fn describe(error: HtmlError) -> Int {\n\
        return match error {\n\
            HtmlError.InputLimit => 0,\n\
            HtmlError.NodeLimit => 1,\n\
            HtmlError.DepthLimit => 2,\n\
            HtmlError.SelectorLimit => 3,\n\
            HtmlError.InvalidSelector(offset) => offset,\n\
            HtmlError.MatchLimit => 5,\n\
            HtmlError.TextLimit => 6,\n\
            HtmlError.SnapshotLimit => 7,\n\
        }\n\
    }\n";
    assert!(errors(complete).is_empty());

    let incomplete = complete.replace("HtmlError.SnapshotLimit => 7,\n", "");
    assert_eq!(errors(&incomplete), [DiagnosticCode::E2010]);

    assert_eq!(
        errors(
            "fn bad(offset: String) -> HtmlError {\n\
                 return HtmlError.InvalidSelector(offset)\n\
             }\n"
        ),
        [DiagnosticCode::E2001]
    );
}

#[test]
fn html_document_and_node_are_not_hash_keys() {
    assert_eq!(
        errors(
            "import std.map as map\n\
             fn lookup(document: HtmlDocument, entries: Map<HtmlDocument, Int>) -> Option<Int> {\n\
                 return map.get(entries, document)\n\
             }\n"
        ),
        [DiagnosticCode::E2021]
    );
    assert_eq!(
        errors(
            "import std.map as map\n\
             fn lookup(node: HtmlNode, entries: Map<HtmlNode, Int>) -> Option<Int> {\n\
                 return map.get(entries, node)\n\
             }\n"
        ),
        [DiagnosticCode::E2021]
    );
}
