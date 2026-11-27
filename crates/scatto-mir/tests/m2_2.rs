use scatto_hir::{ModuleSource, analyze};
use scatto_mir::{Inst, Program, Terminator, lower, verify};
use scatto_types::check;

fn lower_source(source: &str) -> Program {
    let analysis = analyze([ModuleSource::new("src/main.scatto", source)]);
    let checked = check(&analysis);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let program = checked.program.expect("checked program");
    let mir = lower(&program).expect("M2.2 MIR lowering");
    verify(&mir).expect("verified M2.2 MIR");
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
fn generic_function_instance_is_an_ordinary_mir_function() {
    let program = lower_source(
        "fn identity<T>(value: T) -> T {\n    return value\n}\nfn main() -> I32 {\n    return identity<I32>(42)\n}\n",
    );
    let instance = function(&program, "identity<I32>");
    assert_eq!(instance.signature.parameters, [scatto_mir::Type::I32]);
    assert_eq!(instance.signature.return_type, scatto_mir::Type::I32);
    let main = function(&program, "main");
    assert!(main.blocks.iter().any(|block| {
        block.instructions.iter().any(|instruction| {
            matches!(
                instruction,
                Inst::Call {
                    function,
                    ..
                } if *function == instance.id
            )
        })
    }));
}

#[test]
fn generic_struct_layout_and_field_extraction_are_monomorphized() {
    let program = lower_source(
        "struct Box<T> {\n    value: T,\n}\nfn unwrap<T>(box: Box<T>) -> T {\n    return box.value\n}\nfn main() -> U8 {\n    return unwrap(Box { value: 7 })\n}\n",
    );
    let instance = function(&program, "unwrap<U8>");
    assert_eq!(instance.signature.return_type, scatto_mir::Type::U8);
    assert!(instance.blocks.iter().any(|block| {
        block
            .instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::Extract { index: 0, .. }))
    }));
    let main = function(&program, "main");
    assert!(main.blocks.iter().any(|block| {
        block
            .instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::Aggregate { .. }))
    }));
}

#[test]
fn generic_enum_match_uses_the_specialized_tag_layout() {
    let program = lower_source(
        "enum Maybe<T> {\n    None,\n    Some(T),\n}\nfn first<T>(value: Maybe<T>, fallback: T) -> T {\n    return match value {\n        Maybe.Some(item) => item,\n        Maybe.None => fallback,\n    }\n}\nfn main() -> U8 {\n    return first(Maybe.Some(7), 0)\n}\n",
    );
    let instance = function(&program, "first<U8>");
    assert!(
        instance
            .blocks
            .iter()
            .any(|block| { matches!(block.terminator, Terminator::SwitchTag { .. }) })
    );
    assert!(instance.blocks.iter().any(|block| {
        block
            .instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::ExtractVariant { index: 0, .. }))
    }));
}
