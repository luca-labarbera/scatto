use scatto_hir::{ModuleSource, analyze};
use scatto_mir::{AsyncFrameFieldKind, Inst, Layouts, Terminator, Type, TypeKind, lower, verify};
use scatto_types::check;

fn program(source: &str) -> scatto_mir::Program {
    let analysis = analyze([ModuleSource::new("src/main.sctt", source)]);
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
fn temporary_arguments_have_a_native_array_layout() {
    let program = program(include_str!(
        "../../../examples/extensions/cli-arguments/src/main.sctt"
    ));
    let layouts = Layouts::new(&program).expect("argument layouts");
    let array = layouts
        .layout(Type::StringArray)
        .expect("temporary env.args()");
    assert_eq!((array.size(), array.align()), (8, 8));
}

#[test]
fn map_children_get_native_layouts_without_unrelated_type_roots() {
    let program = program(
        "\
import std.io
import std.map as map

fn main() -> Unit effects [Console] {
    io.print_int(map.len(map.empty<String, Int>()))
}
",
    );
    let layouts = Layouts::new(&program).expect("Map child layout");
    let integer = layouts.layout(Type::Int).expect("Map value layout");
    assert_eq!((integer.size(), integer.align()), (8, 8));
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
fn m5_1_distinct_int_has_the_exact_scalar_layout_and_explicit_mir_operations() {
    let program = program(
        "\
type UserId = distinct Int
fn main() -> Int {
    let raw = 42
    let id = UserId(raw)
    return id.value
}
",
    );
    let declaration = program
        .type_declarations
        .iter()
        .find(|declaration| declaration.name == "UserId")
        .expect("distinct declaration");
    let ty = program
        .types
        .nominal_type(declaration.id)
        .expect("nominal distinct type");
    let layouts = Layouts::new(&program).expect("distinct layout");
    let layout = layouts.layout(ty).expect("distinct scalar layout");

    assert_eq!((layout.size(), layout.align()), (8, 8));
    assert!(layouts.fields(ty).is_none());
    assert!(layouts.variants(ty).is_none());
    let main = program
        .functions
        .iter()
        .find(|function| function.name == "main")
        .expect("main function");
    assert!(
        main.blocks
            .iter()
            .flat_map(|block| &block.instructions)
            .any(|instruction| matches!(instruction, Inst::DistinctWrap { .. }))
    );
    assert!(
        main.blocks
            .iter()
            .flat_map(|block| &block.instructions)
            .any(|instruction| matches!(instruction, Inst::DistinctUnwrap { .. }))
    );
}

#[test]
fn m5_1_distinct_scalar_underlyings_keep_the_underlying_layout() {
    let program = program(
        "\
type Enabled = distinct Bool
type Port = distinct I32
type Offset = distinct U64
type Name = distinct String
type Token = distinct Bytes
fn main() -> Unit {
}
",
    );
    let layouts = Layouts::new(&program).expect("distinct layouts");
    for (name, expected) in [
        ("Enabled", (1, 1)),
        ("Port", (4, 4)),
        ("Offset", (8, 8)),
        ("Name", (8, 8)),
        ("Token", (8, 8)),
    ] {
        let declaration = program
            .type_declarations
            .iter()
            .find(|declaration| declaration.name == name)
            .expect("distinct declaration");
        let ty = program
            .types
            .nominal_type(declaration.id)
            .expect("nominal distinct type");
        let layout = layouts.layout(ty).expect("distinct scalar layout");
        assert_eq!((layout.size(), layout.align()), expected, "{name}");
    }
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

#[test]
fn toml_error_and_result_layouts_match_runtime_words() {
    let program = program(
        "\
import std.toml

fn inspect(error: TomlError) -> Int {
    return match error {
        TomlError.Syntax(offset) => offset,
        TomlError.Limit => 1,
        TomlError.InvalidPath => 2,
        TomlError.Missing => 3,
        TomlError.WrongType => 4,
    }
}

fn parse(text: String) -> Result<TomlDocument, TomlError> {
    return toml.parse(text)
}

fn main() -> Unit {
}
",
    );
    let layouts = Layouts::new(&program).expect("layouts");
    let error = Type::TomlError;
    assert_eq!(
        layouts
            .layout(error)
            .map(|layout| (layout.size(), layout.align())),
        Some((16, 8))
    );
    assert_eq!(layouts.payload_offset(error), Some(8));
    assert_eq!(layouts.variant_field_offset(error, 0, 0), Some(8));
    for tag in 1..=4 {
        assert_eq!(layouts.variant_field_offset(error, tag, 0), None);
    }

    let result = layouts
        .layout(Type::TomlDocumentResult)
        .expect("document result layout");
    assert_eq!((result.size(), result.align()), (24, 8));
}

#[test]
fn toml_schema_result_layout_matches_nested_runtime_words() {
    let program = program(
        "\
import std.toml

fn apply(document: TomlDocument, schema: String) -> Result<TomlDocument, TomlSchemaError> {
    return toml.apply_schema(document, schema)
}

fn inspect(error: TomlSchemaError) -> Int {
    return match error {
        TomlSchemaError.Syntax(offset) => offset,
        TomlSchemaError.InvalidSchema(_) => 1,
        TomlSchemaError.Missing(_) => 2,
        TomlSchemaError.WrongType(_) => 3,
        TomlSchemaError.UnknownField(_) => 4,
        TomlSchemaError.Limit => 5,
    }
}

fn main() -> Unit {
}
",
    );
    let layouts = Layouts::new(&program).expect("layouts");
    let error = layouts
        .layout(Type::TomlSchemaError)
        .expect("TomlSchemaError layout");
    assert_eq!((error.size(), error.align()), (16, 8));
    assert_eq!(layouts.payload_offset(Type::TomlSchemaError), Some(8));
    assert_eq!(
        layouts.variant_field_offset(Type::TomlSchemaError, 0, 0),
        Some(8)
    );
    for tag in 1..=4 {
        assert_eq!(
            layouts.variant_field_offset(Type::TomlSchemaError, tag, 0),
            Some(8)
        );
    }
    assert_eq!(
        layouts.variant_field_offset(Type::TomlSchemaError, 5, 0),
        None
    );

    let result = layouts
        .layout(Type::TomlSchemaResult)
        .expect("TomlSchemaResult layout");
    assert_eq!((result.size(), result.align()), (24, 8));
    assert_eq!(layouts.payload_offset(Type::TomlSchemaResult), Some(8));
    assert_eq!(
        layouts.variant_field_offset(Type::TomlSchemaResult, 0, 0),
        Some(8)
    );
    assert_eq!(
        layouts.variant_field_offset(Type::TomlSchemaResult, 1, 0),
        Some(8)
    );
}

#[test]
fn async_frames_preserve_payload_offsets_and_reserve_the_hidden_header() {
    let program = program(
        "\
async fn delayed(value: Int) -> Int {
    return value
}
async fn main() -> Unit effects [Task] {
    let task = delayed(41)
    let _value = await task
}
",
    );
    let delayed = program
        .functions
        .iter()
        .find(|function| function.name == "delayed")
        .expect("delayed function");
    let frame = delayed.async_frame.as_ref().expect("delayed frame");
    assert_eq!(frame.size, 32);
    assert_eq!(frame.align, 8);
    assert_eq!(frame.source_end, 16);
    assert_eq!(frame.result_offset, 0);
    assert_eq!(frame.resume_state_count, 0);
    assert_eq!(frame.fields[0].kind, AsyncFrameFieldKind::Result);
    assert_eq!(frame.fields[1].offset, 8);
    assert!(matches!(
        frame.fields[1].kind,
        AsyncFrameFieldKind::Parameter { .. }
    ));
    assert_eq!(
        frame
            .fields
            .iter()
            .filter(|field| matches!(field.kind, AsyncFrameFieldKind::Header { .. }))
            .map(|field| field.offset)
            .collect::<Vec<_>>(),
        vec![16, 20, 24, 28]
    );

    let main = program
        .functions
        .iter()
        .find(|function| function.name == "main")
        .expect("main function");
    let frame = main.async_frame.as_ref().expect("main frame");
    assert_eq!(frame.size, 48);
    assert_eq!(frame.resume_state_count, 1);
    assert_eq!(frame.resume_points[0].state, 1);
    assert_eq!(
        frame
            .fields
            .iter()
            .filter_map(|field| match field.kind {
                AsyncFrameFieldKind::Local { local } => Some((local.as_u32(), field.offset)),
                _ => None,
            })
            .collect::<Vec<_>>(),
        vec![(0, 16), (1, 24), (2, 32), (3, 40)]
    );
}

#[test]
fn async_resume_points_and_managed_locals_are_deterministic() {
    let program = program(
        "\
async fn one() -> Int {
    return 1
}
async fn two() -> Int {
    return 2
}
async fn echo(value: String) -> String {
    let copy = value
    return copy
}
async fn main() -> Unit effects [Task] {
    let first = one()
    let _a = await first
    let second = two()
    let _b = await second
}
",
    );
    let main = program
        .functions
        .iter()
        .find(|function| function.name == "main")
        .expect("main function");
    let frame = main.async_frame.as_ref().expect("main frame");
    assert_eq!(frame.resume_state_count, 2);
    assert_eq!(
        frame
            .resume_points
            .iter()
            .map(|point| point.state)
            .collect::<Vec<_>>(),
        vec![1, 2]
    );
    assert_ne!(
        (
            frame.resume_points[0].block,
            frame.resume_points[0].instruction
        ),
        (
            frame.resume_points[1].block,
            frame.resume_points[1].instruction
        )
    );

    let echo = program
        .functions
        .iter()
        .find(|function| function.name == "echo")
        .expect("echo function");
    let frame = echo.async_frame.as_ref().expect("echo frame");
    let copy = frame
        .fields
        .iter()
        .find(|field| {
            matches!(
                field.kind,
                AsyncFrameFieldKind::Local { local } if local.as_u32() > 0
            )
        })
        .expect("spilled copy local");
    assert_eq!(copy.ty, Type::String);
    assert_eq!(copy.offset, 32);
    assert_eq!(frame.size, 40);
    assert_eq!(frame.align, 8);
}

#[test]
fn async_awaits_start_resume_blocks() {
    let program = program(
        "\
async fn one() -> Int {
    return 1
}
async fn two() -> Int {
    return 2
}
async fn main() -> Unit effects [Task] {
    let first = one()
    let _a = await first
    let second = two()
    let _b = await second
}
",
    );
    let main = program
        .functions
        .iter()
        .find(|function| function.name == "main")
        .expect("main function");
    let frame = main.async_frame.as_ref().expect("main frame");

    let await_blocks = main
        .blocks
        .iter()
        .filter(|block| {
            block
                .instructions
                .iter()
                .any(|instruction| matches!(instruction, Inst::TaskAwait { .. }))
        })
        .map(|block| block.id)
        .collect::<Vec<_>>();
    assert_eq!(
        frame
            .resume_points
            .iter()
            .map(|point| point.block)
            .collect::<Vec<_>>(),
        await_blocks
    );

    for point in &frame.resume_points {
        assert_eq!(point.instruction, 0);
        let block = main
            .blocks
            .iter()
            .find(|block| block.id == point.block)
            .expect("resume block");
        let [
            Inst::LoadLocal {
                result: reloaded, ..
            },
            Inst::TaskAwait { task, .. },
            ..,
        ] = block.instructions.as_slice()
        else {
            panic!("resume block must begin with a task reload and await");
        };
        assert_eq!(reloaded, task);
        assert_eq!(
            block
                .instructions
                .iter()
                .filter(|instruction| matches!(instruction, Inst::TaskAwait { .. }))
                .count(),
            1
        );
        assert!(main.blocks.iter().any(|candidate| {
            matches!(
                candidate.terminator,
                Terminator::Goto(target) if target == point.block
            )
        }));
    }
}
