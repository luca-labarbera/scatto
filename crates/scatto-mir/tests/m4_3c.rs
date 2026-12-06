use scatto_hir::{ModuleSource, Type, TypeTable, analyze};
use scatto_mir::{
    Block, BlockId, Constant, Function, FunctionId, Inst, Local, LocalId, LocalKind, Program,
    Signature, Terminator, ValueId, lower, verify,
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
fn response_header_values_lowers_as_a_borrowing_string_array_read() {
    let source = "import std.http\n\n\
        fn headers(response: Response) -> Array<String> effects [Network] {\n\
            let values = http.response_header_values(response, \"set-cookie\")\n\
            http.close(response)\n\
            return values\n\
        }\n";
    let checked = check(&analyze([ModuleSource::new("src/main.sctt", source)]));
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let mir = lower(&checked.program.expect("checked program")).expect("MIR lowering");
    verify(&mir).expect("MIR verification");
    assert!(
        mir.functions
            .iter()
            .flat_map(|function| &function.blocks)
            .flat_map(|block| &block.instructions)
            .any(|instruction| matches!(instruction, Inst::HttpResponseHeaderValues { .. }))
    );
}

#[test]
fn response_status_lowers_as_a_borrowing_int_read() {
    let source = r#"import std.http

fn status(response: Response) -> Int effects [Network] {
    let status = http.response_status(response)
    http.close(response)
    return status
}
"#;
    let checked = check(&analyze([ModuleSource::new("src/main.sctt", source)]));
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let mir = lower(&checked.program.expect("checked program")).expect("MIR lowering");
    verify(&mir).expect("MIR verification");

    let instructions = mir
        .functions
        .iter()
        .flat_map(|function| &function.blocks)
        .flat_map(|block| &block.instructions)
        .collect::<Vec<_>>();
    let status_index = instructions
        .iter()
        .position(|instruction| matches!(instruction, Inst::HttpResponseStatus { .. }))
        .expect("response_status MIR instruction");
    let close_index = instructions
        .iter()
        .position(|instruction| matches!(instruction, Inst::HttpClose { .. }))
        .expect("response.close MIR instruction");
    assert!(
        status_index < close_index,
        "status read must borrow before close"
    );
}

#[test]
fn verifier_rejects_non_response_http_status_operand() {
    let source = r#"import std.http

fn status(response: Response, wrong: String) -> Int effects [Network] {
    let _ = wrong
    let status = http.response_status(response)
    http.close(response)
    return status
}
"#;
    let checked = check(&analyze([ModuleSource::new("src/main.sctt", source)]));
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let mut mir = lower(&checked.program.expect("checked program")).expect("MIR lowering");
    verify(&mir).expect("MIR verification");

    let function = mir
        .functions
        .iter_mut()
        .find(|function| function.name == "status")
        .expect("status function");
    let wrong_local = function
        .locals
        .iter()
        .find(|local| local.name.as_deref() == Some("wrong"))
        .expect("wrong String parameter")
        .id;
    let wrong_value = function
        .blocks
        .iter()
        .flat_map(|block| &block.instructions)
        .find_map(|instruction| match instruction {
            Inst::LoadLocal { result, local } if *local == wrong_local => Some(*result),
            _ => None,
        })
        .expect("wrong String load");
    for block in &mut function.blocks {
        for instruction in &mut block.instructions {
            if let Inst::HttpResponseStatus { response, .. } = instruction {
                *response = wrong_value;
            }
        }
    }
    let error = verify(&mir).expect_err("non-Response argument must fail verification");
    assert!(
        error
            .to_string()
            .contains("http.response_status argument must be Response"),
        "{error}"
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

#[test]
fn session_create_and_close_lower_and_verify() {
    let source = "import std.http\n\n\
        fn main() -> Result<Unit, HttpError> effects [Network] {\n\
            let options = (http.session_options(10, 3, 15000, false))?\n\
            let session = (http.session(options))?\n\
            http.session_close(session)\n\
            return Ok(())\n\
        }\n";
    let analysis = analyze([ModuleSource::new("src/main.sctt", source)]);
    let checked = check(&analysis);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let program = checked.program.expect("checked program");
    let mir = lower(&program).expect("session MIR lowering");
    verify(&mir).expect("session MIR verification");
    let instructions = mir
        .functions
        .iter()
        .flat_map(|function| &function.blocks)
        .flat_map(|block| &block.instructions)
        .collect::<Vec<_>>();
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::HttpSessionCreate { .. }))
    );
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::HttpSessionClose { .. }))
    );
    assert!(
        !instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::ResourceClose { .. })),
        "session close must use the dedicated instruction, never generic ResourceClose"
    );
}

#[test]
fn using_session_lowers_to_its_dedicated_close_instruction() {
    let source = "import std.http\n\n\
        fn main() -> Result<Unit, HttpError> effects [Network] {\n\
            let options = (http.session_options(10, 3, 15000, false))?\n\
            using _session = (http.session(options))?\n\
            return Ok(())\n\
        }\n";
    let checked = check(&analyze([ModuleSource::new("src/main.sctt", source)]));
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let mir = lower(&checked.program.expect("checked program")).expect("MIR lowering");
    verify(&mir).expect("MIR verification");
    let instructions = mir
        .functions
        .iter()
        .flat_map(|function| &function.blocks)
        .flat_map(|block| &block.instructions)
        .collect::<Vec<_>>();
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::HttpSessionClose { .. }))
    );
    assert!(
        !instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::ResourceClose { .. }))
    );
}

#[test]
fn verifier_rejects_session_close_on_a_non_session() {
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
                return_type: Type::Unit,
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
                            value: 1,
                            ty: Type::Int,
                        },
                    },
                    Inst::HttpSessionClose {
                        result: ValueId::new(1),
                        session: ValueId::new(0),
                    },
                ],
                terminator: Terminator::Return(Some(ValueId::new(1))),
            }],
        }],
    };
    let error = verify(&program).expect_err("non-session close must fail verification");
    assert!(
        error
            .to_string()
            .contains("http.session_close argument must be HttpSession"),
        "{error}"
    );
}

#[test]
fn verifier_rejects_session_get_on_a_non_session() {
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
                return_type: Type::Unit,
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
                            value: 1,
                            ty: Type::Int,
                        },
                    },
                    Inst::HttpRequest {
                        result: ValueId::new(1),
                        session: Some(ValueId::new(0)),
                        method_and_body: None,
                        stream: false,
                        url: ValueId::new(0),
                        options: ValueId::new(0),
                        payload: Type::ResponseHttpResult,
                    },
                ],
                terminator: Terminator::Return(Some(ValueId::new(1))),
            }],
        }],
    };
    let error = verify(&program).expect_err("non-session get must fail verification");
    assert!(
        error
            .to_string()
            .contains("HTTP session must be HttpSession"),
        "{error}"
    );
}

#[test]
fn verifier_accepts_a_well_typed_session_create() {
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
                parameters: vec![Type::SessionOptions],
                return_type: Type::HttpSessionResult,
            },
            params: vec![LocalId::new(0)],
            locals: vec![Local {
                id: LocalId::new(0),
                name: Some("options".to_owned()),
                ty: Type::SessionOptions,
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
                    Inst::HttpSessionCreate {
                        result: ValueId::new(1),
                        options: ValueId::new(0),
                    },
                ],
                terminator: Terminator::Return(Some(ValueId::new(1))),
            }],
        }],
    };
    verify(&program).expect("well-typed session create must verify");
}

#[test]
fn verifier_accepts_a_well_typed_session_get() {
    let mut types = TypeTable::default();
    let payload = types.tuple(vec![Type::ResponseHttpResult, Type::U64]);
    let task = types.task(Type::ResponseHttpResult);
    let program = Program {
        types,
        type_declarations: Vec::new(),
        functions: vec![Function {
            id: FunctionId::new(0),
            source_path: "src/main.sctt".to_owned(),
            module_path: "main".to_owned(),
            name: "main".to_owned(),
            is_async: false,
            async_frame: None,
            signature: Signature {
                parameters: vec![Type::HttpSession, Type::String, Type::RequestOptions],
                return_type: task,
            },
            params: vec![LocalId::new(0), LocalId::new(1), LocalId::new(2)],
            locals: vec![
                Local {
                    id: LocalId::new(0),
                    name: Some("session".to_owned()),
                    ty: Type::HttpSession,
                    kind: LocalKind::Parameter,
                },
                Local {
                    id: LocalId::new(1),
                    name: Some("url".to_owned()),
                    ty: Type::String,
                    kind: LocalKind::Parameter,
                },
                Local {
                    id: LocalId::new(2),
                    name: Some("options".to_owned()),
                    ty: Type::RequestOptions,
                    kind: LocalKind::Parameter,
                },
            ],
            entry: BlockId::new(0),
            blocks: vec![Block {
                id: BlockId::new(0),
                instructions: vec![
                    Inst::LoadLocal {
                        result: ValueId::new(0),
                        local: LocalId::new(0),
                    },
                    Inst::LoadLocal {
                        result: ValueId::new(1),
                        local: LocalId::new(1),
                    },
                    Inst::LoadLocal {
                        result: ValueId::new(2),
                        local: LocalId::new(2),
                    },
                    Inst::HttpRequest {
                        result: ValueId::new(3),
                        session: Some(ValueId::new(0)),
                        method_and_body: None,
                        stream: false,
                        url: ValueId::new(1),
                        options: ValueId::new(2),
                        payload,
                    },
                ],
                terminator: Terminator::Return(Some(ValueId::new(3))),
            }],
        }],
    };
    verify(&program).expect("well-typed session get must verify");
}

#[test]
fn response_stream_calls_lower_and_verify() {
    let source = r#"import std.array
import std.http

async fn main() -> Result<Unit, HttpError> effects [Network, Task] {
    let options = (http.session_options(10, 3, 15000, false))?
    using session = (http.session(options))?
    using stream = (await http.session_stream(session, "https://example.com/", http.defaults()))?
    let _status = http.stream_status(stream)
    let headers = http.stream_header_values(stream, "content-type")
    let _header_count = array.len(headers)
    while true {
        let _chunk = (await http.stream_next(stream, 4096))?
    }
}
"#;
    let checked = check(&analyze([ModuleSource::new("src/main.sctt", source)]));
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let mir = lower(&checked.program.expect("checked program")).expect("MIR lowering");
    verify(&mir).expect("MIR verification");

    let instructions = mir
        .functions
        .iter()
        .flat_map(|function| &function.blocks)
        .flat_map(|block| &block.instructions)
        .collect::<Vec<_>>();
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::HttpRequest { stream: true, .. }))
    );
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::HttpStreamNext { .. }))
    );
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::HttpStreamStatus { .. }))
    );
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::HttpStreamHeaderValues { .. }))
    );
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::HttpStreamClose { .. })),
        "using ResponseStream must lower cleanup through HttpStreamClose"
    );
    assert!(
        !instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::ResourceClose { .. })),
        "ResponseStream must never use generic ResourceClose"
    );
    let function = mir
        .functions
        .iter()
        .find(|function| function.name == "main")
        .expect("async stream function");
    let stream_local = function
        .locals
        .iter()
        .find(|local| {
            local.kind == scatto_mir::LocalKind::Using && local.ty == Type::ResponseStream
        })
        .expect("using stream local");
    assert!(
        function.blocks.iter().any(|block| {
            matches!(
                &block.terminator,
                scatto_mir::Terminator::Checkpoint { cleanup, .. }
                    if cleanup.contains(&stream_local.id)
            )
        }),
        "async loop checkpoint must carry stream cleanup for cancellation"
    );
}

#[test]
fn verifier_rejects_stream_close_on_a_non_stream_resource() {
    let program = program_with_parameters(
        TypeTable::default(),
        vec![Type::Int],
        Type::Unit,
        vec![Inst::HttpStreamClose {
            result: ValueId::new(1),
            stream: ValueId::new(0),
        }],
        ValueId::new(1),
    );
    let error = verify(&program).expect_err("non-stream close must fail verification");
    assert!(
        error
            .to_string()
            .contains("http.stream_close argument must be ResponseStream"),
        "{error}"
    );
}

#[test]
fn verifier_rejects_wrong_session_stream_task_payload() {
    let mut types = TypeTable::default();
    let payload = types.tuple(vec![Type::ResponseHttpResult, Type::U64]);
    let task = types.task(Type::ResponseStreamHttpResult);
    let program = program_with_parameters(
        types,
        vec![Type::HttpSession, Type::String, Type::RequestOptions],
        task,
        vec![Inst::HttpRequest {
            result: ValueId::new(3),
            session: Some(ValueId::new(0)),
            method_and_body: None,
            stream: true,
            url: ValueId::new(1),
            options: ValueId::new(2),
            payload,
        }],
        ValueId::new(3),
    );
    let error = verify(&program).expect_err("wrong session_stream payload must fail verification");
    assert!(
        error
            .to_string()
            .contains("HTTP request task payload must contain its Result and request id"),
        "{error}"
    );
}

#[test]
fn verifier_rejects_wrong_stream_next_task_payload() {
    let mut types = TypeTable::default();
    let payload = types.tuple(vec![Type::ResponseStreamHttpResult, Type::U64]);
    let task = types.task(Type::StreamChunkHttpResult);
    let program = program_with_parameters(
        types,
        vec![Type::ResponseStream, Type::Int],
        task,
        vec![Inst::HttpStreamNext {
            result: ValueId::new(2),
            stream: ValueId::new(0),
            max_chunk_bytes: ValueId::new(1),
            payload,
        }],
        ValueId::new(2),
    );
    let error = verify(&program).expect_err("wrong stream_next payload must fail verification");
    assert!(
        error
            .to_string()
            .contains("http.stream_next payload must contain its Result and request id"),
        "{error}"
    );
}

fn program_with_parameters(
    types: TypeTable,
    parameter_types: Vec<Type>,
    return_type: Type,
    body: Vec<Inst>,
    returned: ValueId,
) -> Program {
    let params = (0..parameter_types.len())
        .map(|index| LocalId::new(index as u32))
        .collect::<Vec<_>>();
    let locals = parameter_types
        .iter()
        .enumerate()
        .map(|(index, ty)| Local {
            id: LocalId::new(index as u32),
            name: Some(format!("arg{index}")),
            ty: *ty,
            kind: LocalKind::Parameter,
        })
        .collect::<Vec<_>>();
    let mut instructions = params
        .iter()
        .enumerate()
        .map(|(index, local)| Inst::LoadLocal {
            result: ValueId::new(index as u32),
            local: *local,
        })
        .collect::<Vec<_>>();
    instructions.extend(body);
    Program {
        types,
        type_declarations: Vec::new(),
        functions: vec![Function {
            id: FunctionId::new(0),
            source_path: "src/main.sctt".to_owned(),
            module_path: "main".to_owned(),
            name: "main".to_owned(),
            is_async: false,
            async_frame: None,
            signature: Signature {
                parameters: parameter_types,
                return_type,
            },
            params,
            locals,
            entry: BlockId::new(0),
            blocks: vec![Block {
                id: BlockId::new(0),
                instructions,
                terminator: Terminator::Return(Some(returned)),
            }],
        }],
    }
}
