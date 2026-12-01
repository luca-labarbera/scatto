use scatto_hir::{ModuleSource, Type, TypeTable, analyze};
use scatto_mir::{
    Block, BlockId, Constant, Function, FunctionId, Inst, Program, Signature, Terminator, ValueId,
    lower, verify,
};
use scatto_types::check;

#[test]
fn session_options_calls_lower_and_verify() {
    let source = "import std.http\n\n\
        fn configure() -> Result<Unit, HttpError> {\n\
            let options = (http.session_options(10, 3, 15000, false))?\n\
            let widened = (http.with_redirect_origin(options, \"https://example.com\"))?\n\
            let _ = widened\n\
            return Ok(())\n\
        }\n";
    let analysis = analyze([ModuleSource::new("src/main.sctt", source)]);
    let checked = check(&analysis);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let program = checked.program.expect("checked program");
    let mir = lower(&program).expect("session options MIR lowering");
    verify(&mir).expect("session options MIR verification");
    let instructions = mir
        .functions
        .iter()
        .flat_map(|function| &function.blocks)
        .flat_map(|block| &block.instructions)
        .collect::<Vec<_>>();
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::HttpSessionOptions { .. }))
    );
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::HttpWithRedirectOrigin { .. }))
    );
}

#[test]
fn verifier_rejects_wrong_session_option_operand_types() {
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
                parameters: vec![],
                return_type: Type::SessionOptionsResult,
            },
            params: vec![],
            locals: vec![],
            entry: BlockId::new(0),
            blocks: vec![Block {
                id: BlockId::new(0),
                instructions: vec![
                    Inst::Const {
                        result: ValueId::new(0),
                        value: Constant::Integer {
                            value: 10,
                            ty: Type::Int,
                        },
                    },
                    Inst::Const {
                        result: ValueId::new(1),
                        value: Constant::Integer {
                            value: 0,
                            ty: Type::Int,
                        },
                    },
                    Inst::HttpSessionOptions {
                        result: ValueId::new(2),
                        max_idle_connections: ValueId::new(0),
                        max_idle_connections_per_host: ValueId::new(0),
                        max_idle_age_ms: ValueId::new(0),
                        cookie_jar: ValueId::new(1),
                    },
                ],
                terminator: Terminator::Return(Some(ValueId::new(2))),
            }],
        }],
    };
    let error = verify(&program).expect_err("wrong cookie operand must fail verification");
    assert!(
        error.to_string().contains("cookie jar flag must be Bool"),
        "{error}"
    );
}
