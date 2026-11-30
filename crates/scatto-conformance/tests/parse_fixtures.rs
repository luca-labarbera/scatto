use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use scatto_syntax::{SyntaxNode, parse};

fn fixture_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/parse")
}

fn sources(directory: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<_> = fs::read_dir(directory)
        .expect("fixture directory is readable")
        .map(|entry| entry.expect("fixture entry is readable").path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "sctt")
        })
        .collect();
    paths.sort();
    paths
}

fn dump_node(node: &SyntaxNode, depth: usize, output: &mut String) {
    writeln!(output, "{}{:?}", "  ".repeat(depth), node.kind()).unwrap();
    for child in node.children_with_tokens() {
        if let Some(token) = child.as_token() {
            if token.kind().is_trivia() {
                continue;
            }
            writeln!(
                output,
                "{}{:?} {:?}",
                "  ".repeat(depth + 1),
                token.kind(),
                token.text()
            )
            .unwrap();
        } else if let Some(node) = child.as_node() {
            dump_node(node, depth + 1, output);
        }
    }
}

#[test]
fn pass_fixtures_match_cst_snapshots_and_are_lossless() {
    let directory = fixture_root().join("pass");
    let paths = sources(&directory);
    assert!(!paths.is_empty(), "no parser pass fixtures found");

    for source_path in paths {
        let source = fs::read_to_string(&source_path).expect("fixture source is UTF-8");
        let parsed = parse(&source);
        assert!(
            parsed.diagnostics.is_empty(),
            "{}: {:?}",
            source_path.display(),
            parsed.diagnostics
        );
        assert_eq!(parsed.syntax.text().to_string(), source);

        let mut tree = String::new();
        dump_node(&parsed.syntax, 0, &mut tree);
        let snapshot_path = source_path.with_extension("tree");
        let expected = fs::read_to_string(&snapshot_path)
            .unwrap_or_else(|error| panic!("{}: {error}", snapshot_path.display()));
        assert_eq!(
            tree,
            expected,
            "CST snapshot mismatch for {}",
            source_path.display()
        );
    }
}

#[test]
fn fail_fixtures_match_diagnostic_codes_and_spans() {
    let directory = fixture_root().join("fail");
    let paths = sources(&directory);
    assert!(!paths.is_empty(), "no parser fail fixtures found");

    for source_path in paths {
        let source = fs::read_to_string(&source_path).expect("fixture source is UTF-8");
        let parsed = parse(&source);
        assert_eq!(parsed.syntax.text().to_string(), source);

        let mut actual = String::new();
        for diagnostic in &parsed.diagnostics {
            writeln!(
                actual,
                "{}:{}..{}",
                diagnostic.code,
                diagnostic.range.start(),
                diagnostic.range.end()
            )
            .unwrap();
        }
        let expected_path = source_path.with_extension("diagnostics");
        let expected = fs::read_to_string(&expected_path)
            .unwrap_or_else(|error| panic!("{}: {error}", expected_path.display()));
        assert_eq!(
            actual,
            expected,
            "diagnostic snapshot mismatch for {}",
            source_path.display()
        );
    }
}

#[test]
fn design_examples_are_lossless_and_only_use_explicit_stage_gates() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let paths = sources(&directory);
    assert!(!paths.is_empty(), "no design examples found");

    for source_path in paths {
        let source = fs::read_to_string(&source_path).expect("example source is UTF-8");
        let parsed = parse(&source);
        assert_eq!(
            parsed.syntax.text().to_string(),
            source,
            "{} lost source text",
            source_path.display()
        );
        assert!(
            parsed.diagnostics.iter().all(|diagnostic| {
                matches!(diagnostic.code, scatto_diagnostics::DiagnosticCode::E0003)
            }),
            "{} must not contain E0001/E0002/E0004: {:?}",
            source_path.display(),
            parsed.diagnostics
        );
        let implemented_example = source_path.file_name().is_some_and(|name| {
            name == "hello.sctt"
                || name == "result.sctt"
                || name == "http.sctt"
                || name == "user_id.sctt"
                || name == "refinement.sctt"
                || name == "hole.sctt"
        });
        if implemented_example {
            assert!(
                parsed.diagnostics.is_empty(),
                "implemented syntax example must parse cleanly: {:?}",
                parsed.diagnostics
            );
        } else {
            assert!(
                !parsed.diagnostics.is_empty(),
                "{} contains staged syntax but emitted no E0003",
                source_path.display()
            );
        }
    }
}
