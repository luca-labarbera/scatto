use scatto_diagnostics::DiagnosticCode;
use scatto_syntax::{
    ByteRange, Parse, SyntaxKind, SyntaxLimits, SyntaxNode, checked_tokens, parse,
    parse_with_limits,
};

#[test]
fn checked_token_stream_matches_tree_tokens_and_diagnostics() {
    let source = include_str!("../../../fixtures/fmt/surface.sctt");
    let tree = parse(source);
    assert!(tree.diagnostics.is_empty());
    let from_tree: Vec<_> = tree
        .syntax
        .descendants_with_tokens()
        .filter_map(|element| element.into_token())
        .map(|token| (token.kind(), token.text_range()))
        .collect();
    let tokens = checked_tokens(source).expect("fixture parses");
    assert_eq!(tokens.len(), from_tree.len());
    for (checked, (kind, range)) in tokens.into_iter().zip(from_tree) {
        assert_eq!(checked.kind, kind);
        assert_eq!(checked.range.start(), usize::from(range.start()));
        assert_eq!(checked.range.end(), usize::from(range.end()));
    }

    let deep = format!(
        "fn f()->Int {{ return {}1{} }}",
        "(".repeat(300),
        ")".repeat(300)
    );
    for invalid in ["fn broken( {\n", "fn f()->Int { return @ }", deep.as_str()] {
        let diagnostics = checked_tokens(invalid).expect_err("invalid fixture is rejected");
        assert_eq!(diagnostics, parse(invalid).diagnostics);
    }
}

fn range_of(source: &str, needle: &str) -> ByteRange {
    let start = source
        .find(needle)
        .expect("fixture contains the expected text");
    ByteRange::new(start, start + needle.len()).expect("fixture range is ordered")
}

fn first_descendant(parse: &Parse, kind: SyntaxKind) -> SyntaxNode {
    parse
        .syntax
        .descendants()
        .find(|node| node.kind() == kind)
        .unwrap_or_else(|| panic!("missing {kind:?} in {}", parse.syntax.text()))
}

fn direct_operator(node: &SyntaxNode) -> Option<SyntaxKind> {
    node.children_with_tokens()
        .filter_map(|element| element.into_token())
        .map(|token| token.kind())
        .find(|kind| {
            matches!(
                kind,
                SyntaxKind::PLUS
                    | SyntaxKind::MINUS
                    | SyntaxKind::STAR
                    | SyntaxKind::SLASH
                    | SyntaxKind::PERCENT
                    | SyntaxKind::LT
                    | SyntaxKind::LT_EQ
                    | SyntaxKind::GT
                    | SyntaxKind::GT_EQ
                    | SyntaxKind::EQ_EQ
                    | SyntaxKind::BANG_EQ
                    | SyntaxKind::AMP_AMP
                    | SyntaxKind::PIPE_PIPE
            )
        })
}

fn return_expression(parse: &Parse) -> SyntaxNode {
    let return_stmt = first_descendant(parse, SyntaxKind::RETURN_STMT);
    return_stmt
        .children()
        .find(|node| node.kind() == SyntaxKind::BINARY_EXPR)
        .expect("return statement contains a binary expression")
}

#[test]
fn parse_preserves_every_source_character_and_builds_a_function_tree() {
    let source = "// lead\nimport std.io as io\n\npub fn add(a: Int, b: Int) -> Int {\n    return a + b\n}\n";
    let parsed = parse(source);

    assert_eq!(parsed.syntax.text().to_string(), source);
    assert_eq!(parsed.syntax.kind(), SyntaxKind::SOURCE_FILE);
    assert_eq!(
        parsed
            .syntax
            .children()
            .filter(|node| node.kind() == SyntaxKind::IMPORT_DECL)
            .count(),
        1
    );
    assert_eq!(
        parsed
            .syntax
            .children()
            .filter(|node| node.kind() == SyntaxKind::FUNCTION_DECL)
            .count(),
        1
    );
}

#[test]
fn m5_1_distinct_int_declaration_is_parsed_as_a_type_declaration() {
    let source = "pub type UserId = distinct Int\n";
    let parsed = parse(source);

    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    assert_eq!(parsed.syntax.text().to_string(), source);
    let declaration = first_descendant(&parsed, SyntaxKind::DISTINCT_TYPE_DECL);
    assert_eq!(declaration.text().to_string(), source.trim_end());
    assert!(
        declaration
            .children()
            .any(|node| node.kind() == SyntaxKind::TYPE_REF)
    );
}

#[test]
fn m5_1_alias_declaration_is_parsed_and_generic_forms_stay_staged() {
    let alias = "pub type UserId = Int\n";
    let parsed = parse(alias);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    assert_eq!(parsed.syntax.text().to_string(), alias);
    let declaration = first_descendant(&parsed, SyntaxKind::TYPE_ALIAS_DECL);
    assert_eq!(declaration.text().to_string(), alias.trim_end());
    assert!(
        declaration
            .children()
            .any(|node| node.kind() == SyntaxKind::TYPE_REF)
    );

    for source in ["type UserId<T> = distinct Int", "type UserId<T> = Int"] {
        let marker = "type";
        let parsed = parse(source);
        assert!(
            parsed.diagnostics.iter().any(|diagnostic| {
                diagnostic.code == DiagnosticCode::E0003
                    && diagnostic.range == range_of(source, marker)
            }),
            "expected staged E0003 at `{marker}`, got {:?}",
            parsed.diagnostics
        );
    }

    let refinement = "type Small = Int where self in 1..=10 && self > 0";
    let parsed = parse(refinement);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    assert_eq!(
        parsed
            .syntax
            .descendants()
            .filter(|node| node.kind() == SyntaxKind::REFINEMENT_CONSTRAINT)
            .count(),
        2
    );

    let malformed = "type Small = Int where self >";
    let parsed = parse(malformed);
    assert!(
        parsed
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::E0002),
        "{:?}",
        parsed.diagnostics
    );
}

#[test]
fn pratt_parser_applies_documented_precedence_and_associativity() {
    let parsed = parse("fn main() -> Bool {\n    return 1 + 2 * 3 == 7 && !false\n}\n");
    assert!(
        parsed.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        parsed.diagnostics
    );

    let root = return_expression(&parsed);
    assert_eq!(direct_operator(&root), Some(SyntaxKind::AMP_AMP));

    let equality = root
        .children()
        .find(|node| node.kind() == SyntaxKind::BINARY_EXPR)
        .expect("left operand of && is equality");
    assert_eq!(direct_operator(&equality), Some(SyntaxKind::EQ_EQ));

    let addition = equality
        .children()
        .find(|node| node.kind() == SyntaxKind::BINARY_EXPR)
        .expect("left operand of == is addition");
    assert_eq!(direct_operator(&addition), Some(SyntaxKind::PLUS));

    let multiplication = addition
        .children()
        .find(|node| node.kind() == SyntaxKind::BINARY_EXPR)
        .expect("right operand of + is multiplication");
    assert_eq!(direct_operator(&multiplication), Some(SyntaxKind::STAR));
}

#[test]
fn m1_statements_imports_and_calls_parse_without_errors() {
    let source = "\
import std.io

fn main() -> Unit effects [Console] {
    let mut total: Int = 1
    total = total + 2
    if total < 10 {
        total = total * 2
    } else {
        total = 10
    }
    while total > 0 {
        if total == 5 {
            break
        }
        total = total - 1
        continue
    }
    io.print_int(total)
}
";
    let parsed = parse(source);
    assert!(
        parsed.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        parsed.diagnostics
    );
    assert_eq!(parsed.syntax.text().to_string(), source);
}

#[test]
fn newline_after_operator_continues_but_newline_before_operator_ends_expression() {
    let continued = parse("fn main() -> Int {\n    return 1 +\n        2\n}\n");
    assert!(
        continued.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        continued.diagnostics
    );

    let terminated = parse("fn main() -> Int {\n    return 1\n        + 2\n}\n");
    assert!(
        terminated
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::E0002),
        "expected E0002, got {:?}",
        terminated.diagnostics
    );
}

#[test]
fn recognized_staged_features_emit_e0003_at_the_feature_span() {
    let cases = [
        ("const C: Int = 1", "const", "const declaration"),
        (
            "fn main() -> Unit { let x = [1, 2] }",
            "[1, 2]",
            "array expression",
        ),
    ];

    for (source, feature, label) in cases {
        let parsed = parse(source);
        let expected = range_of(source, feature);
        assert!(
            parsed.diagnostics.iter().any(|diagnostic| {
                diagnostic.code == DiagnosticCode::E0003 && diagnostic.range == expected
            }),
            "{label}: expected E0003 at {expected:?}, got {:?}",
            parsed.diagnostics
        );
    }
}

#[test]
fn array_for_statement_parses_without_stage_diagnostics() {
    let parsed = parse("fn main(items: Array<Int>) -> Unit { for item in items {} }");
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    assert!(
        parsed
            .syntax
            .descendants()
            .any(|node| node.kind() == SyntaxKind::FOR_STMT)
    );
}

#[test]
fn typed_holes_parse_as_expressions_with_their_source_name() {
    let source = "fn main() -> Int {\n    return ??calculate\n}\n";
    let parsed = parse(source);
    assert!(
        parsed.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        parsed.diagnostics
    );
    assert_eq!(parsed.syntax.text().to_string(), source);
    let hole = first_descendant(&parsed, SyntaxKind::HOLE_EXPR);
    assert_eq!(hole.text().to_string(), "??calculate");
    assert!(
        hole.children_with_tokens()
            .filter_map(|element| element.into_token())
            .any(|token| token.kind() == SyntaxKind::IDENT && token.text() == "calculate")
    );

    let malformed = parse("fn main() -> Unit { let value = ?? }");
    assert!(
        malformed
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::E0002),
        "expected E0002, got {:?}",
        malformed.diagnostics
    );
}

#[test]
fn async_functions_await_and_task_types_parse_without_errors() {
    let source = "\
async fn load(value: Int) -> Int {
    return value
}

async fn main() -> Unit effects [Task] {
    let task: Task<Int> = load(42)
    let value = await task
}
";
    let parsed = parse(source);
    assert!(
        parsed.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        parsed.diagnostics
    );
    assert_eq!(parsed.syntax.text().to_string(), source);
    assert_eq!(
        parsed
            .syntax
            .children()
            .filter(|node| node.kind() == SyntaxKind::FUNCTION_DECL)
            .filter(|node| {
                node.children_with_tokens()
                    .filter_map(|element| element.into_token())
                    .any(|token| token.kind() == SyntaxKind::ASYNC)
            })
            .count(),
        2
    );
    assert_eq!(
        parsed
            .syntax
            .descendants()
            .filter(|node| node.kind() == SyntaxKind::UNARY_EXPR)
            .filter(|node| {
                node.children_with_tokens()
                    .filter_map(|element| element.into_token())
                    .any(|token| token.kind() == SyntaxKind::AWAIT)
            })
            .count(),
        1
    );
}

#[test]
fn using_bindings_parse_without_staged_syntax_errors() {
    let source =
        "fn main() -> Unit effects [FileRead] {\n    using file = fs.open(\"data.txt\")?\n}\n";
    let parsed = parse(source);
    assert!(
        parsed.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        parsed.diagnostics
    );
    assert_eq!(parsed.syntax.text().to_string(), source);
    assert_eq!(
        parsed
            .syntax
            .descendants()
            .filter(|node| node.kind() == SyntaxKind::USING_STMT)
            .count(),
        1
    );
}

#[test]
fn malformed_input_recovers_without_losing_source_or_panicking() {
    let source = "fn main( -> Unit {\n    let value = ;\n    return 1\n";
    let parsed = parse(source);

    assert_eq!(parsed.syntax.text().to_string(), source);
    assert!(
        parsed
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::E0002)
    );
}

#[test]
fn parser_depth_and_diagnostic_counts_are_bounded() {
    let limits = SyntaxLimits {
        max_parser_depth: 4,
        max_diagnostics: 3,
        ..SyntaxLimits::default()
    };
    let source = "fn main() -> Unit { let x = (((((1))))) }";
    let parsed = parse_with_limits(source, limits);

    assert_eq!(parsed.syntax.text().to_string(), source);
    assert!(parsed.diagnostics.len() <= limits.max_diagnostics);
    assert!(
        parsed
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::E0004)
    );
}

#[test]
fn deterministic_ascii_parser_smoke_never_panics_or_drops_source() {
    let mut state = 0x5eed_cafeu32;
    for _ in 0..256 {
        let mut source = String::new();
        for _ in 0..96 {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            source.push((32 + (state % 95) as u8) as char);
        }
        let parsed = parse(&source);
        assert_eq!(parsed.syntax.text().to_string(), source);
    }
}

#[test]
fn chained_nonassociative_comparisons_are_rejected_explicitly() {
    let source = "fn main() -> Bool { return 1 < 2 < 3 }";
    let parsed = parse(source);
    let second_operator = range_of(source, "<").start();
    let second_operator = source[second_operator + 1..]
        .find('<')
        .map(|offset| second_operator + 1 + offset)
        .expect("fixture contains two comparison operators");
    let expected = ByteRange::new(second_operator, second_operator + 1).unwrap();

    assert!(
        parsed.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == DiagnosticCode::E0003 && diagnostic.range == expected
        }),
        "expected chained-comparison E0003 at {expected:?}, got {:?}",
        parsed.diagnostics
    );
}

#[test]
fn condition_brace_is_a_block_not_a_record_literal() {
    let source = "fn main() -> Unit { if true { return } else { return } }";
    let parsed = parse(source);

    assert!(
        parsed.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        parsed.diagnostics
    );
    let if_statement = first_descendant(&parsed, SyntaxKind::IF_STMT);
    assert_eq!(
        if_statement
            .children()
            .filter(|node| node.kind() == SyntaxKind::BLOCK)
            .count(),
        2
    );
}

#[test]
fn semicolons_separate_same_line_statements_and_missing_separators_are_diagnosed() {
    let separated = parse("fn main() -> Unit { let x = 1; return }");
    assert!(
        separated.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        separated.diagnostics
    );

    let missing = parse("fn main() -> Unit { let x = 1 return }");
    assert!(
        missing
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::E0002),
        "expected E0002, got {:?}",
        missing.diagnostics
    );
}

#[test]
fn parameter_trailing_comma_and_multiline_calls_are_accepted() {
    let source = "\
fn add(
    a: Int,
    b: Int,
) -> Int {
    return a + b
}

fn main() -> Int {
    return add(
        20,
        22
    )
}
";
    let parsed = parse(source);
    assert!(
        parsed.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        parsed.diagnostics
    );
    assert_eq!(
        parsed
            .syntax
            .descendants()
            .filter(|node| node.kind() == SyntaxKind::CALL_EXPR)
            .count(),
        1
    );
}

#[test]
fn unknown_types_are_left_for_resolution() {
    let unknown = parse("fn main(value: LocalType) -> Unit { return }");
    assert!(
        unknown
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.code != DiagnosticCode::E0003),
        "unknown names must not become E0003: {:?}",
        unknown.diagnostics
    );

    let containers = parse(
        "fn collect(values: Array<Int>) -> Result<Map<String, Array<Int>>, IndexError> {\n    return Err(IndexError.OutOfBounds)\n}\n",
    );
    assert!(
        containers.diagnostics.is_empty(),
        "container types must be enabled in M3.2: {:?}",
        containers.diagnostics
    );

    let string = parse("fn main() -> Unit { let value = \"text\" }");
    assert!(
        string
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.code != DiagnosticCode::E0003),
        "String values are available in M3.1: {:?}",
        string.diagnostics
    );
    assert!(
        string
            .syntax
            .descendants()
            .any(|node| node.kind() == SyntaxKind::LITERAL_EXPR),
        "string literal must produce a LITERAL_EXPR node"
    );
}

#[test]
fn effect_sets_accept_the_closed_m3_names_and_reject_unknown_names() {
    for source in [
        "fn main() -> Unit effects [] {}",
        "fn main() -> Unit effects [Console] {}",
        "fn main() -> Unit effects [Network, FileRead, FileWrite, Database, Process, Clock, Random, Env, Trap, Native, Task] {}",
        "fn main() -> Unit effects [Network] {}",
    ] {
        let parsed = parse(source);
        assert!(
            parsed.diagnostics.is_empty(),
            "{source}: {:?}",
            parsed.diagnostics
        );
    }

    let unsupported = parse("fn main() -> Unit effects [Telepathy] {}");
    assert!(
        unsupported
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::E0003)
    );
}

#[test]
fn path_and_post_call_field_access_are_distinct_lossless_nodes() {
    let path = parse("fn main() -> Unit { std.io.print_int(1) }");
    assert!(
        path.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        path.diagnostics
    );
    assert!(
        path.syntax
            .descendants()
            .any(|node| node.kind() == SyntaxKind::PATH_EXPR && node.text() == "std.io.print_int")
    );

    let field = parse("fn main() -> Unit { get_user().name }");
    assert!(
        field.diagnostics.is_empty(),
        "field access after a call must parse: {:?}",
        field.diagnostics
    );
    assert!(
        field
            .syntax
            .descendants()
            .any(|node| node.kind() == SyntaxKind::FIELD_EXPR && node.text() == "get_user().name")
    );
}

#[test]
fn m2_1_aggregate_and_propagation_surface_parses_without_diagnostics() {
    let source = r#"
struct Point {
    x: I32,
    pub y: I32,
}

enum MaybeInt {
    None,
    Some(I32),
}

fn choose(value: Option<I32>) -> I32 {
    let pair = (value, 1.5)
    let point = Point { x: 1, y: 2, }
    let copied = point.x
    return match value {
        Some(x) => x,
        None => pair.0,
    }
}

fn propagate(value: Result<I32, U8>) -> Result<I32, U8> {
    let x = value?
    return Ok(x)
}
"#;
    let parsed = parse(source);
    assert!(
        parsed.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        parsed.diagnostics
    );
    for kind in [
        SyntaxKind::STRUCT_DECL,
        SyntaxKind::ENUM_DECL,
        SyntaxKind::TUPLE_EXPR,
        SyntaxKind::RECORD_EXPR,
        SyntaxKind::TUPLE_FIELD,
        SyntaxKind::TRY_EXPR,
        SyntaxKind::MATCH_EXPR,
        SyntaxKind::MATCH_ARM,
        SyntaxKind::PATTERN_VARIANT,
        SyntaxKind::TYPE_ARG_LIST,
    ] {
        assert!(
            parsed.syntax.descendants().any(|node| node.kind() == kind),
            "missing {kind:?} in parsed M2.1 surface"
        );
    }
}

#[test]
fn m2_2_generic_surface_parses_without_diagnostics() {
    let source = r#"
struct Box<T> {
    value: T,
}

enum Pair<A, B> {
    Both(A, B),
    Empty,
}

fn identity<T>(value: T) -> T {
    return value
}

fn first<A, B>(value: Pair<A, B>) -> Option<A> {
    return match value {
        Pair.Both(first, _) => Some(first),
        Pair.Empty => None,
    }
}

fn main() -> Unit {
    let number = identity<Int>(1)
    let inferred = identity(number)
    let pair = Pair.Both(number, true)
    let maybe = first<Int, Bool>(pair)
}
"#;
    let parsed = parse(source);

    assert!(
        parsed.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        parsed.diagnostics
    );
    for kind in [
        SyntaxKind::TYPE_PARAM_LIST,
        SyntaxKind::TYPE_PARAM,
        SyntaxKind::TYPE_ARG_LIST,
        SyntaxKind::CALL_EXPR,
    ] {
        assert!(
            parsed.syntax.descendants().any(|node| node.kind() == kind),
            "missing {kind:?} in parsed M2.2 surface"
        );
    }
}

#[test]
fn explicit_type_arguments_include_tuple_types() {
    let source = "fn main() -> Unit { let decoded = json.decode<Array<(Int, String)>>(text) }";
    let parsed = parse(source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let call = first_descendant(&parsed, SyntaxKind::CALL_EXPR);
    let arguments = call
        .children()
        .find(|node| node.kind() == SyntaxKind::TYPE_ARG_LIST)
        .unwrap();
    assert_eq!(arguments.text().to_string(), "<Array<(Int, String)>>");

    for chained in [
        "fn main() -> Unit { let bad = x < f(y) > (z) }",
        "fn main() -> Unit { let bad = x < (y) > (z) }",
    ] {
        let parsed = parse(chained);
        let operator = chained.rfind('>').unwrap();
        let operator = ByteRange::new(operator, operator + 1).unwrap();
        assert!(parsed.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == DiagnosticCode::E0003 && diagnostic.range == operator
        }));
    }
}

#[test]
fn m2_2_explicit_type_argument_limit_reports_e0004() {
    let arguments = (0..65)
        .map(|index| format!("T{index}"))
        .collect::<Vec<_>>()
        .join(", ");
    let source = format!("fn main(value: Unsupported<{arguments}>) -> Unit {{\n}}\n");
    let parsed = parse(&source);

    assert!(
        parsed.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == DiagnosticCode::E0004 && diagnostic.range == range_of(&source, "T64")
        }),
        "expected E0004 at the 65th argument, got {:?}",
        parsed.diagnostics
    );
}

#[test]
fn m2_2_capability_bounds_remain_staged() {
    let source = "fn identity<T: Copy>(value: T) -> T { return value }";
    let parsed = parse(source);

    assert!(
        parsed.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == DiagnosticCode::E0003 && diagnostic.range == range_of(source, "Copy")
        }),
        "expected E0003 at the bound, got {:?}",
        parsed.diagnostics
    );
}

#[test]
fn first_class_function_calls_are_not_silently_accepted_in_m1() {
    let parsed = parse("fn main() -> Unit { factory()(1) }");
    assert!(
        parsed
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::E0003),
        "expected E0003, got {:?}",
        parsed.diagnostics
    );
}

#[test]
fn reserved_top_level_declarations_are_rejected_as_staged_syntax() {
    for source in [
        "trait Printable {}",
        "impl Printable {}",
        "class User {}",
        "macro make() {}",
        "pub trait Public {}",
    ] {
        let parsed = parse(source);
        assert!(
            parsed
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == DiagnosticCode::E0003),
            "{source}: {:?}",
            parsed.diagnostics
        );
    }
}

#[test]
fn left_associative_arithmetic_groups_from_the_left() {
    let parsed = parse("fn main() -> Int { return 10 - 3 - 2 }");
    assert!(
        parsed.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        parsed.diagnostics
    );
    let root = return_expression(&parsed);
    assert_eq!(direct_operator(&root), Some(SyntaxKind::MINUS));
    let left = root
        .children()
        .find(|node| node.kind() == SyntaxKind::BINARY_EXPR)
        .expect("left operand is subtraction");
    assert_eq!(direct_operator(&left), Some(SyntaxKind::MINUS));
}

#[test]
fn name_and_path_ranges_exclude_leading_trivia() {
    let source = "fn main() -> Int {\n    let value = 1\n    return value\n}\n";
    let parsed = parse(source);
    let path_node = parsed
        .syntax
        .descendants()
        .find(|node| node.kind() == SyntaxKind::PATH && node.text() == "value")
        .expect("return path exists");

    assert_eq!(
        usize::from(path_node.text_range().start()),
        source.rfind("value").unwrap()
    );

    let literal = parsed
        .syntax
        .descendants()
        .find(|node| node.kind() == SyntaxKind::LITERAL_EXPR && node.text() == "1")
        .expect("integer literal exists");
    assert_eq!(
        usize::from(literal.text_range().start()),
        source.find("1").unwrap()
    );

    let await_source = "async fn main() -> Unit effects [Task] {\n    let task = load()\n    let value = await task\n}\n";
    let parsed = parse(await_source);
    let await_operand = parsed
        .syntax
        .descendants()
        .find(|node| node.kind() == SyntaxKind::PATH && node.text() == "task")
        .expect("await operand path exists");
    assert_eq!(
        usize::from(await_operand.text_range().start()),
        await_source.rfind("task").unwrap()
    );
}
