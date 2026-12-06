use scatto_hir::{ModuleSource, Type, TypeTable, analyze};
use scatto_mir::{
    Block, BlockId, Function, FunctionId, Inst, Local, LocalId, LocalKind, Program, Signature,
    Terminator, ValueId, lower, verify,
};
use scatto_types::check;

#[test]
fn std_http_calls_lower_to_http_intrinsics_and_verify() {
    let source = "import std.http\n\n\
        async fn fetch() -> Result<String, HttpError> effects [Network, Task] {\n\
            let options = http.defaults()\n\
            let response = (await http.get(\"https://example.com/\", options))?\n\
            let body = (await http.body_text(response, 1024))?\n\
            return Ok(body)\n\
        }\n";
    let analysis = analyze([ModuleSource::new("src/main.sctt", source)]);
    let checked = check(&analysis);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let program = checked.program.expect("checked program");
    let mir = lower(&program).expect("std.http MIR lowering");
    verify(&mir).expect("std.http MIR verification");
    let instructions = mir
        .functions
        .iter()
        .flat_map(|function| &function.blocks)
        .flat_map(|block| &block.instructions)
        .collect::<Vec<_>>();
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::HttpDefaults { .. })),
        "missing HttpDefaults"
    );
    assert!(
        instructions.iter().any(|instruction| matches!(
            instruction,
            Inst::HttpRequest {
                session: None,
                stream: false,
                ..
            }
        )),
        "missing HttpGet"
    );
    assert!(
        instructions.iter().any(|instruction| matches!(
            instruction,
            Inst::HttpBody {
                mode: scatto_mir::HttpBodyMode::Text,
                ..
            }
        )),
        "missing HttpBody"
    );
}

#[test]
fn http_error_match_lowers_to_a_verified_switch_tag() {
    let source = "fn classify(error: HttpError) -> Int {\n\
            return match error {\n\
                HttpError.Timeout => 1,\n\
                _ => 0,\n\
            }\n\
        }\n";
    let analysis = analyze([ModuleSource::new("src/main.sctt", source)]);
    let checked = check(&analysis);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let program = checked.program.expect("checked program");
    let mir = lower(&program).expect("HttpError match MIR lowering");
    verify(&mir).expect("HttpError match MIR verification");
    assert!(
        mir.functions
            .iter()
            .flat_map(|function| &function.blocks)
            .any(|block| matches!(
                &block.terminator,
                Terminator::SwitchTag { cases, .. }
                    if cases.iter().any(|(tag, _)| *tag == 5)
            )),
        "missing HttpError.Timeout switch tag"
    );
}

#[test]
fn verifier_rejects_closing_a_response_resource() {
    let program = Program {
        types: TypeTable::default(),
        type_declarations: Vec::new(),
        functions: vec![Function {
            id: FunctionId::new(0),
            source_path: "src/main.sctt".to_owned(),
            module_path: "main".to_owned(),
            name: "main".to_owned(),
            is_async: false,
            async_frame: None,
            signature: Signature {
                parameters: vec![Type::Response],
                return_type: Type::Unit,
            },
            params: vec![LocalId::new(0)],
            locals: vec![Local {
                id: LocalId::new(0),
                name: Some("response".to_owned()),
                ty: Type::Response,
                kind: LocalKind::Parameter,
            }],
            entry: BlockId::new(0),
            blocks: vec![Block {
                id: BlockId::new(0),
                instructions: vec![
                    Inst::LoadLocal {
                        result: ValueId::new(0),
                        local: LocalId::new(0),
                    },
                    Inst::ResourceClose {
                        result: ValueId::new(1),
                        resource: ValueId::new(0),
                    },
                ],
                terminator: Terminator::Return(None),
            }],
        }],
    };
    let error = verify(&program).expect_err("closing a Response must fail verification");
    assert!(error.to_string().contains("closable"), "{error}");
}

#[test]
fn http_form_field_keeps_earlier_tuple_values_across_try() {
    let source = r#"import std.array
import std.http

fn field_value() -> Result<String, HttpError> {
    return Ok("synthetic")
}

fn body() -> Result<Bytes, HttpError> {
    let fields: Array<(String, String)> = array.empty()
    return http.form_encode(array.push(fields, ("csrf", field_value()?)))
}
"#;
    let analysis = analyze([ModuleSource::new("src/main.sctt", source)]);
    let checked = check(&analysis);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let program = lower(&checked.program.expect("checked program")).expect("form lowering");
    verify(&program).expect("tuple operands survive propagation of a later field");
}
