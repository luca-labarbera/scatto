use scatto_hir::{ModuleSource, analyze};
use scatto_mir::{Layouts, Type, TypeKind, lower, verify};
use scatto_types::check;

fn program(source: &str) -> scatto_mir::Program {
    let analysis = analyze([ModuleSource::new("src/main.scatto", source)]);
    let checked = check(&analysis);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let program = lower(&checked.program.expect("checked program")).expect("MIR lowering");
    verify(&program).expect("verified layout source");
    program
}

fn parameter(program: &scatto_mir::Program, name: &str, index: usize) -> Type {
    program
        .functions
        .iter()
        .find(|function| function.name == name)
        .expect("named function")
        .signature
        .parameters[index]
}

#[test]
fn struct_padding_offsets_and_alignment_follow_the_abi() {
    let program = program(
        "\
struct Padded {
    first: U8,
    second: U64,
    third: U16,
}
fn inspect(value: Padded) -> Bool {
    return value == value
}
fn main() -> Unit {
}
",
    );
    let layouts = Layouts::new(&program).expect("layouts");
    let declaration = &program.type_declarations[0];
    let ty = program
        .types
        .nominal_type(declaration.id)
        .expect("nominal type");
    let layout = layouts.layout(ty).expect("struct layout");

    assert_eq!((layout.size(), layout.align()), (24, 8));
    assert_eq!(layouts.field_offset(ty, 0), Some(0));
    assert_eq!(layouts.field_offset(ty, 1), Some(8));
    assert_eq!(layouts.field_offset(ty, 2), Some(16));
}

#[test]
fn enums_options_results_and_tuples_use_the_documented_tag_layout() {
    let program = program(
        "\
enum Tagged {
    Small(U8),
    Wide(I64),
}
fn tagged(value: Tagged, option: Option<U8>, result: Result<U8, U16>, pair: (U8, U64)) -> Bool {
    return value == value && option == option && result == result && pair == pair
}
fn main() -> Unit {
}
",
    );
    let layouts = Layouts::new(&program).expect("layouts");
    let declaration = &program.type_declarations[0];
    let tagged = program
        .types
        .nominal_type(declaration.id)
        .expect("nominal type");
    let option = parameter(&program, "tagged", 1);
    let result = parameter(&program, "tagged", 2);
    let pair = parameter(&program, "tagged", 3);

    let tagged_layout = layouts.layout(tagged).expect("enum layout");
    assert_eq!((tagged_layout.size(), tagged_layout.align()), (16, 8));
    assert_eq!(layouts.payload_offset(tagged), Some(8));
    assert_eq!(layouts.variant_field_offset(tagged, 0, 0), Some(8));
    assert_eq!(layouts.variant_field_offset(tagged, 1, 0), Some(8));

    assert!(matches!(program.types.kind(option), TypeKind::Option(_)));
    let option_layout = layouts.layout(option).expect("option layout");
    assert_eq!((option_layout.size(), option_layout.align()), (8, 4));
    assert_eq!(layouts.payload_offset(option), Some(4));

    assert!(matches!(program.types.kind(result), TypeKind::Result(_, _)));
    let result_layout = layouts.layout(result).expect("result layout");
    assert_eq!((result_layout.size(), result_layout.align()), (8, 4));
    assert_eq!(layouts.variant_field_offset(result, 1, 0), Some(4));

    let pair_layout = layouts.layout(pair).expect("tuple layout");
    assert_eq!((pair_layout.size(), pair_layout.align()), (16, 8));
    assert_eq!(layouts.field_offset(pair, 0), Some(0));
    assert_eq!(layouts.field_offset(pair, 1), Some(8));
}

#[test]
fn multi_field_enum_variants_use_a_complete_payload_layout() {
    let program = program(
        "\
enum Mixed {
    Data(U8, U64, U16),
    Empty,
}
fn inspect(value: Mixed) -> Bool {
    return value == value
}
fn main() -> Unit {
}
",
    );
    let layouts = Layouts::new(&program).expect("layouts");
    let declaration = &program.type_declarations[0];
    let mixed = program
        .types
        .nominal_type(declaration.id)
        .expect("nominal type");
    let layout = layouts.layout(mixed).expect("enum layout");

    assert_eq!((layout.size(), layout.align()), (32, 8));
    assert_eq!(layouts.payload_offset(mixed), Some(8));
    assert_eq!(layouts.variant_field_offset(mixed, 0, 0), Some(8));
    assert_eq!(layouts.variant_field_offset(mixed, 0, 1), Some(16));
    assert_eq!(layouts.variant_field_offset(mixed, 0, 2), Some(24));
    assert_eq!(layouts.variant_field_offset(mixed, 1, 0), None);
}

#[test]
fn json_value_and_path_errors_use_the_documented_managed_layout() {
    let program = program(
        "\
fn inspect(_value: Value) -> JsonError {
    return JsonError.Syntax(\"root\")
}
fn main() -> Unit {
}
",
    );
    let layouts = Layouts::new(&program).expect("layouts");
    let value = parameter(&program, "inspect", 0);
    let error = program
        .functions
        .iter()
        .find(|function| function.name == "inspect")
        .expect("inspect function")
        .signature
        .return_type;

    let value_layout = layouts.layout(value).expect("Value layout");
    assert_eq!((value_layout.size(), value_layout.align()), (16, 8));

    let error_layout = layouts.layout(error).expect("JsonError layout");
    assert_eq!((error_layout.size(), error_layout.align()), (16, 8));
    assert_eq!(layouts.payload_offset(error), Some(8));
    for variant in 0..6 {
        assert_eq!(layouts.variant_field_offset(error, variant, 0), Some(8));
    }
}
