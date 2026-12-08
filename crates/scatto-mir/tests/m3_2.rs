use scatto_hir::{ModuleSource, Type, analyze};
use scatto_mir::{Inst, Program, lower, verify};
use scatto_types::check;

fn lower_source(source: &str) -> Program {
    let analysis = analyze([ModuleSource::new("src/main.sctt", source)]);
    let checked = check(&analysis);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let program = checked.program.expect("checked program");
    let mir = lower(&program).expect("M3.2 MIR lowering");
    verify(&mir).expect("verified M3.2 MIR");
    mir
}

fn mutate_first(program: &mut Program, mut mutation: impl FnMut(&mut Inst) -> bool) {
    for function in &mut program.functions {
        for block in &mut function.blocks {
            for instruction in &mut block.instructions {
                if mutation(instruction) {
                    return;
                }
            }
        }
    }
    panic!("expected MIR instruction was not emitted");
}

#[test]
fn container_operations_lower_to_verified_explicit_mir() {
    let program = lower_source(
        "\
import std.array as array
import std.map as map

fn main() -> Unit {
    let empty = array.empty<Int>()
    let pushed = array.push(empty, 1)
    let _first = array.get(pushed, 0)
    let _changed = array.set(pushed, 0, 2)
    let _slice = array.slice(pushed, 0, 1)
    let _reverse = array.reverse(pushed)
    let _concat = array.concat(pushed, empty)
    let _length = array.len(pushed)
    let empty_map = map.empty<String, Int>()
    let filled = map.insert(empty_map, \"key\", 1)
    let _value = map.get(filled, \"key\")
    let _values = map.values(filled)
    let _pairs = map.entries(filled)
}
",
    );

    let instructions = program
        .functions
        .iter()
        .flat_map(|function| &function.blocks)
        .flat_map(|block| &block.instructions)
        .collect::<Vec<_>>();
    for expected in [
        "array.empty",
        "array.push",
        "array.get",
        "array.set",
        "array.slice",
        "array.reverse",
        "array.concat",
        "array.len",
        "map.empty",
        "map.insert",
        "map.get",
        "map.values",
        "map.entries",
    ] {
        assert!(
            instructions.iter().any(|instruction| matches!(
                (expected, instruction),
                ("array.empty", Inst::ArrayEmpty { .. })
                    | ("array.push", Inst::ArrayPush { .. })
                    | ("array.get", Inst::ArrayGet { .. })
                    | ("array.set", Inst::ArraySet { .. })
                    | ("array.slice", Inst::ArraySlice { .. })
                    | ("array.reverse", Inst::ArrayReverse { .. })
                    | ("array.concat", Inst::ArrayConcat { .. })
                    | ("array.len", Inst::ArrayLen { .. })
                    | ("map.empty", Inst::MapEmpty { .. })
                    | ("map.insert", Inst::MapInsert { .. })
                    | ("map.get", Inst::MapGet { .. })
                    | ("map.values", Inst::MapValues { .. })
                    | ("map.entries", Inst::MapEntries { .. })
            )),
            "missing {expected} instruction"
        );
    }
}

#[test]
fn verifier_rejects_container_type_mismatches() {
    let source = "\
import std.array as array
import std.map as map

fn main() -> Unit {
    let values = array.push(array.empty<Int>(), 1)
    let _first = array.get(values, 0)
    let _slice = array.slice(values, 0, 1)
    let entries = map.insert(map.empty<String, Int>(), \"key\", 1)
    let _value = map.get(entries, \"key\")
}
";

    let mut bad_get = lower_source(source);
    mutate_first(&mut bad_get, |instruction| match instruction {
        Inst::ArrayGet { array, index, .. } => {
            *index = *array;
            true
        }
        _ => false,
    });
    assert!(
        verify(&bad_get)
            .unwrap_err()
            .to_string()
            .contains("array.get index must be Int")
    );

    let mut bad_push = lower_source(source);
    mutate_first(&mut bad_push, |instruction| match instruction {
        Inst::ArrayPush { array, value, .. } => {
            *value = *array;
            true
        }
        _ => false,
    });
    assert!(
        verify(&bad_push)
            .unwrap_err()
            .to_string()
            .contains("array.push value type does not match")
    );

    let mut bad_slice = lower_source(source);
    mutate_first(&mut bad_slice, |instruction| match instruction {
        Inst::ArraySlice { array, end, .. } => {
            *end = *array;
            true
        }
        _ => false,
    });
    assert!(
        verify(&bad_slice)
            .unwrap_err()
            .to_string()
            .contains("array.slice bounds must be Int")
    );

    let mut bad_key = lower_source(source);
    mutate_first(&mut bad_key, |instruction| match instruction {
        Inst::MapEmpty { key, .. } => {
            *key = Type::Float;
            true
        }
        _ => false,
    });
    assert!(
        verify(&bad_key)
            .unwrap_err()
            .to_string()
            .contains("map.empty key type is not Hash-capable")
    );

    let mut bad_insert = lower_source(source);
    mutate_first(&mut bad_insert, |instruction| match instruction {
        Inst::MapInsert { key, value, .. } => {
            *value = *key;
            true
        }
        _ => false,
    });
    assert!(
        verify(&bad_insert)
            .unwrap_err()
            .to_string()
            .contains("map.insert value type does not match")
    );
}
