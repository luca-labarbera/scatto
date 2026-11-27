use scatto_hir::{ModuleSource, analyze};
use scatto_mir::{Inst, Program, Terminator, lower, verify};
use scatto_types::check;

fn lower_source(source: &str) -> Program {
    let analysis = analyze([ModuleSource::new("src/main.scatto", source)]);
    let checked = check(&analysis);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let program = checked.program.expect("checked program");
    let mir = lower(&program).expect("M2.1 MIR lowering");
    verify(&mir).expect("verified M2.1 MIR");
    mir
}

fn function<'a>(program: &'a Program, name: &str) -> &'a scatto_mir::Function {
    program
        .functions
        .iter()
        .find(|function| function.name == name)
        .expect("named MIR function")
}

#[test]
fn struct_values_cross_calls_and_copy_on_assignment() {
    let program = lower_source(
        "\
struct Pair {
    left: I32,
    right: I32,
}
fn make(value: I32) -> Pair {
    return Pair { left: value, right: value + 1 }
}
fn main() -> I32 {
    let pair = make(20)
    let copy = pair
    return copy.left + copy.right
}
",
    );
    let make = function(&program, "make");
    let main = function(&program, "main");

    assert!(
        make.blocks
            .iter()
            .any(|block| matches!(block.terminator, Terminator::Return(Some(_))))
    );
    assert!(make.blocks.iter().any(|block| {
        block
            .instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::Aggregate { .. }))
    }));
    assert!(
        main.blocks
            .iter()
            .flat_map(|block| &block.instructions)
            .filter(|instruction| matches!(instruction, Inst::StoreLocal { .. }))
            .count()
            >= 2
    );
}

#[test]
fn enum_match_and_option_payload_extraction_are_explicit() {
    let program = lower_source(
        "\
enum Choice {
    Value(I32),
    Empty,
}
fn choose(input: Option<I32>) -> I32 {
    return match input {
        Some(value) => value,
        None => 0,
    }
}
fn score(choice: Choice) -> I32 {
    return match choice {
        Choice.Value(value) => value,
        Choice.Empty => -1,
    }
}
fn main() -> I32 {
    return choose(Some(42)) + score(Choice.Value(1))
}
",
    );
    for name in ["choose", "score"] {
        let function = function(&program, name);
        assert!(
            function
                .blocks
                .iter()
                .any(|block| { matches!(block.terminator, Terminator::SwitchTag { .. }) })
        );
        assert!(function.blocks.iter().any(|block| {
            block
                .instructions
                .iter()
                .any(|instruction| matches!(instruction, Inst::ExtractVariant { .. }))
        }));
    }
}

#[test]
fn result_propagation_builds_err_and_ok_edges() {
    let program = lower_source(
        "\
enum Failure {
    Bad,
}
fn twice(value: Result<I32, Failure>) -> Result<I32, Failure> {
    let number = value?
    return Ok(number * 2)
}
fn main() -> Result<I32, Failure> {
    return twice(Ok(21))
}
",
    );
    let twice = function(&program, "twice");
    assert_eq!(
        twice
            .blocks
            .iter()
            .filter(|block| matches!(block.terminator, Terminator::SwitchTag { .. }))
            .count(),
        1
    );
    assert!(twice.blocks.iter().any(|block| {
        block.instructions.iter().any(|instruction| {
            matches!(
                instruction,
                Inst::Aggregate {
                    variant: Some(0),
                    ..
                }
            )
        })
    }));
    assert!(twice.blocks.iter().any(|block| {
        block.instructions.iter().any(|instruction| {
            matches!(
                instruction,
                Inst::Aggregate {
                    variant: Some(1),
                    ..
                }
            )
        })
    }));
}

#[test]
fn exhaustive_wildcard_matches_do_not_leave_unreachable_trap_blocks() {
    let program = lower_source(
        "\
enum Failure {
    Code(U8),
}
fn twice(value: Result<I32, Failure>) -> Result<I32, Failure> {
    let number = value?
    return Ok(number * 2)
}
fn score(value: Result<I32, Failure>) -> Int {
    return match value {
        Ok(_) => 0,
        Err(Failure.Code(code)) => match code {
            7 => 42,
            _ => 0,
        },
    }
}
fn main() -> Int {
    return score(twice(Err(Failure.Code(7))))
}
",
    );
    assert!(program.functions.iter().any(|item| item.name == "score"));
}

#[test]
fn float_and_fixed_width_operations_keep_their_mir_types() {
    let program = lower_source(
        "\
fn mix(factor: F32) -> F32 {
    let scaled = factor * 0.5
    return scaled + 1.0
}
fn bump(value: U16) -> U16 {
    return value + 1
}
fn main() -> Unit {
}
",
    );
    let mix = function(&program, "mix");
    assert!(mix.blocks.iter().any(|block| {
        block.instructions.iter().any(|instruction| {
            matches!(
                instruction,
                Inst::Const {
                    value: scatto_mir::Constant::Float { .. },
                    ..
                }
            )
        })
    }));
    let bump = function(&program, "bump");
    assert_eq!(bump.signature.parameters, [scatto_mir::Type::U16]);
    assert_eq!(bump.signature.return_type, scatto_mir::Type::U16);
}

#[test]
fn verifier_rejects_invalid_aggregate_variant_and_field_arity() {
    let mut invalid_tag = lower_source(
        "\
enum Choice {
    Value(I32),
    Empty,
}
fn main() -> Choice {
    return Choice.Value(1)
}
",
    );
    let aggregate = invalid_tag
        .functions
        .iter_mut()
        .flat_map(|function| &mut function.blocks)
        .flat_map(|block| &mut block.instructions)
        .find_map(|instruction| match instruction {
            Inst::Aggregate { variant, .. } => Some(variant),
            _ => None,
        })
        .expect("aggregate constructor");
    *aggregate = Some(9);
    assert!(
        verify(&invalid_tag)
            .unwrap_err()
            .to_string()
            .contains("variant tag 9")
    );

    let mut missing_field = lower_source(
        "\
struct Pair {
    left: I32,
    right: I32,
}
fn main() -> Pair {
    return Pair { left: 1, right: 2 }
}
",
    );
    let fields = missing_field
        .functions
        .iter_mut()
        .flat_map(|function| &mut function.blocks)
        .flat_map(|block| &mut block.instructions)
        .find_map(|instruction| match instruction {
            Inst::Aggregate { fields, .. } => Some(fields),
            _ => None,
        })
        .expect("aggregate constructor");
    fields.pop();
    assert!(
        verify(&missing_field)
            .unwrap_err()
            .to_string()
            .contains("aggregate field count mismatch")
    );
}

#[test]
fn verifier_rejects_duplicate_switch_tags_and_out_of_range_constants() {
    let mut duplicate = lower_source(
        "\
enum Choice {
    Value(I32),
    Empty,
}
fn main(choice: Choice) -> I32 {
    return match choice {
        Choice.Value(value) => value,
        Choice.Empty => 0,
    }
}
",
    );
    let cases = duplicate
        .functions
        .iter_mut()
        .flat_map(|function| &mut function.blocks)
        .find_map(|block| match &mut block.terminator {
            Terminator::SwitchTag { cases, .. } => Some(cases),
            _ => None,
        })
        .expect("tag switch");
    let repeated = cases[0];
    cases.push(repeated);
    assert!(
        verify(&duplicate)
            .unwrap_err()
            .to_string()
            .contains("repeats case tag")
    );

    let mut out_of_range =
        lower_source("fn main() -> U8 {\n    let value: U8 = 1\n    return value\n}\n");
    let constant = out_of_range
        .functions
        .iter_mut()
        .flat_map(|function| &mut function.blocks)
        .flat_map(|block| &mut block.instructions)
        .find_map(|instruction| match instruction {
            Inst::Const {
                value: scatto_mir::Constant::Integer { value, ty },
                ..
            } if *ty == scatto_mir::Type::U8 => Some(value),
            _ => None,
        })
        .expect("U8 constant");
    *constant = 300;
    assert!(
        verify(&out_of_range)
            .unwrap_err()
            .to_string()
            .contains("outside the declared type")
    );
}
