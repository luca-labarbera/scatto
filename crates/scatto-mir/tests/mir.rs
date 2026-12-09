use std::collections::{BTreeMap, BTreeSet};

use scatto_hir::{AnalysisOptions, ModuleSource, Type, TypeTable, analyze, analyze_with_options};
use scatto_mir::{
    BinaryOp, Block, BlockId, Constant, Function, FunctionId, Inst, JsonBuildOperation,
    JsonDecodeProfile, JsonEncodeProfile, Local, LocalId, LocalKind, NumericOp, Program, Signature,
    TaskCombinator, Terminator, TrapCode, ValueId, lower, lower_owned, verify,
};
use scatto_types::{CheckedExpr, CheckedExprKind, CheckedStmt, check};

fn lower_source(source: &str) -> Program {
    let analysis = analyze([ModuleSource::new("src/main.sctt", source)]);
    let checked = check(&analysis);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let program = checked.program.expect("checked program");
    let mir = lower(&program).expect("MIR lowering");
    verify(&mir).expect("verified MIR");
    mir
}

#[test]
fn owned_lowering_matches_borrowed_lowering() {
    let analysis = analyze([ModuleSource::new(
        "src/main.sctt",
        "struct Pair {\n    left: Int,\n    right: Int,\n}\n\nasync fn compute() -> Int {\n    return 7\n}\n\nfn main() -> Unit {\n    let pair = Pair { left: 1, right: 2 }\n    let _sum = pair.left + pair.right\n}\n",
    )]);
    let checked = check(&analysis);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let checked = checked.program.expect("checked program");
    let borrowed = lower(&checked).expect("borrowed MIR lowering");
    let owned = lower_owned(checked).expect("owned MIR lowering");
    assert_eq!(borrowed, owned);
    verify(&owned).expect("owned MIR verification");
}

fn function<'a>(program: &'a Program, name: &str) -> &'a Function {
    program
        .functions
        .iter()
        .find(|function| function.name == name)
        .expect("named MIR function")
}

#[test]
fn task_combinators_lower_to_verified_instructions_and_require_complete_shapes() {
    let source = "\
import std.task

async fn int_task() -> Int {
    return 1
}

async fn result_task() -> Result<Int, FsError> {
    return Ok(1)
}

async fn main() -> Unit effects [Task] {
    let first = int_task()
    let second = int_task()
    let _joined = await task.join2(first, second)
    let third = result_task()
    let fourth = result_task()
    let _tried = await task.try_join2(third, fourth)
    let fifth = int_task()
    let _timed = await task.timeout(fifth, 1)
}
";
    let program = lower_source(source);
    let main = function(&program, "main");
    let mut combinators = main
        .blocks
        .iter()
        .flat_map(|block| block.instructions.iter())
        .filter_map(|instruction| match instruction {
            Inst::TaskCombinator { combinator, .. } => Some(*combinator),
            _ => None,
        });
    assert_eq!(combinators.next(), Some(TaskCombinator::Join2));
    assert_eq!(combinators.next(), Some(TaskCombinator::TryJoin2));
    assert_eq!(combinators.next(), Some(TaskCombinator::Timeout));
    assert!(combinators.next().is_none());

    let mut invalid = program.clone();
    let main = invalid
        .functions
        .iter_mut()
        .find(|function| function.name == "main")
        .expect("main function");
    let instruction = main
        .blocks
        .iter_mut()
        .flat_map(|block| block.instructions.iter_mut())
        .find(|instruction| {
            matches!(
                instruction,
                Inst::TaskCombinator {
                    combinator: TaskCombinator::Join2,
                    ..
                }
            )
        })
        .expect("join2 instruction");
    let Inst::TaskCombinator { second, .. } = instruction else {
        unreachable!("filtered task combinator");
    };
    *second = None;
    let error = verify(&invalid).expect_err("incomplete join2 must fail verification");
    assert!(error.message.contains("join has no second task"), "{error}");
}

#[test]
fn time_sleep_lowers_to_a_task_handle_and_resumable_await() {
    let program = lower_source(
        "import std.time\n\
async fn main() -> Unit effects [Clock, Task] {\n\
    let _completed = await time.sleep(7)\n\
}\n",
    );
    let main = function(&program, "main");
    let (task_result, delay, payload) = main
        .blocks
        .iter()
        .flat_map(|block| &block.instructions)
        .find_map(|instruction| match instruction {
            Inst::TimeSleep {
                result,
                delay,
                payload,
            } => Some((*result, *delay, *payload)),
            _ => None,
        })
        .expect("time.sleep task instruction");
    assert!(matches!(
        program.types.kind(payload),
        scatto_hir::TypeKind::Result(Type::Unit, Type::TaskError)
    ));
    assert!(
        main.blocks
            .iter()
            .flat_map(|block| &block.instructions)
            .any(|instruction| matches!(
                instruction,
                Inst::Const {
                    result,
                    value: Constant::Integer { value: 7, ty: Type::Int },
                } if result == &delay
            ))
    );

    let task_type = program
        .types
        .task_type(payload)
        .expect("time.sleep task type");
    let stored_task_local = main
        .blocks
        .iter()
        .flat_map(|block| &block.instructions)
        .find_map(|instruction| match instruction {
            Inst::StoreLocal { local, value } if *value == task_result => Some(*local),
            _ => None,
        })
        .expect("time.sleep handle stored in frame local");
    assert_eq!(
        main.locals[stored_task_local.as_u32() as usize].ty,
        task_type
    );

    let (resume_block, destination) = main
        .blocks
        .iter()
        .find_map(|block| {
            let Some(Inst::TaskAwait {
                task, destination, ..
            }) = block.instructions.get(1)
            else {
                return None;
            };
            let Some(Inst::LoadLocal { result, local }) = block.instructions.first() else {
                return None;
            };
            (*result == *task && *local == stored_task_local).then_some((block.id, *destination))
        })
        .expect("frame-backed task reload feeds resume await");
    assert_eq!(
        main.locals[destination.as_u32() as usize].ty,
        payload,
        "await destination stores the runtime Result payload"
    );
    assert_eq!(
        main.async_frame
            .as_ref()
            .expect("async frame")
            .resume_points
            .iter()
            .map(|point| point.block)
            .collect::<Vec<_>>(),
        vec![resume_block]
    );
}

#[test]
fn verifier_rejects_time_sleep_payloads_that_do_not_match_the_runtime_result() {
    let mut program = lower_source(
        "import std.time\n\
async fn main() -> Unit effects [Clock, Task] {\n\
    let _completed = await time.sleep(7)\n\
}\n",
    );
    let main = program
        .functions
        .iter_mut()
        .find(|function| function.name == "main")
        .expect("main function");
    let sleep = main
        .blocks
        .iter_mut()
        .flat_map(|block| &mut block.instructions)
        .find(|instruction| matches!(instruction, Inst::TimeSleep { .. }))
        .expect("time.sleep task instruction");
    let Inst::TimeSleep { payload, .. } = sleep else {
        unreachable!("filtered time.sleep")
    };
    *payload = Type::IntNumericResult;

    let error = verify(&program).expect_err("invalid timer result payload must fail");
    assert_eq!(
        error.message,
        "time.sleep payload must be Result<Unit,TaskError>"
    );
}

#[test]
fn m5_1_distinct_wrap_and_unwrap_verifier_enforce_exact_nominal_types() {
    let source = "\
type UserId = distinct Int
fn main() -> Int {
    let _flag = true
    let raw = 42
    let id = UserId(raw)
    return id.value
}
";
    let program = lower_source(source);

    let mut invalid_wrap = program.clone();
    let function = invalid_wrap
        .functions
        .iter_mut()
        .find(|function| function.name == "main")
        .expect("main function");
    let flag_value = function
        .blocks
        .iter()
        .flat_map(|block| &block.instructions)
        .find_map(|instruction| match instruction {
            Inst::Const {
                result,
                value: Constant::Bool(true),
            } => Some(*result),
            _ => None,
        })
        .expect("bool constant");
    let wrap = function
        .blocks
        .iter_mut()
        .flat_map(|block| &mut block.instructions)
        .find(|instruction| matches!(instruction, Inst::DistinctWrap { .. }))
        .expect("distinct wrap");
    let Inst::DistinctWrap { value, .. } = wrap else {
        unreachable!("filtered distinct wrap")
    };
    *value = flag_value;
    let error = verify(&invalid_wrap).expect_err("distinct wrap must reject Bool");
    assert!(error.message.contains("exact underlying type"), "{error}");

    let mut invalid_unwrap = program;
    let function = invalid_unwrap
        .functions
        .iter_mut()
        .find(|function| function.name == "main")
        .expect("main function");
    let raw_value = function
        .blocks
        .iter()
        .flat_map(|block| &block.instructions)
        .find_map(|instruction| match instruction {
            Inst::Const {
                result,
                value:
                    Constant::Integer {
                        value: 42,
                        ty: Type::Int,
                    },
            } => Some(*result),
            _ => None,
        })
        .expect("integer constant");
    let unwrap = function
        .blocks
        .iter_mut()
        .flat_map(|block| &mut block.instructions)
        .find(|instruction| matches!(instruction, Inst::DistinctUnwrap { .. }))
        .expect("distinct unwrap");
    let Inst::DistinctUnwrap { value, .. } = unwrap else {
        unreachable!("filtered distinct unwrap")
    };
    *value = raw_value;
    let error = verify(&invalid_unwrap).expect_err("unwrap must reject plain Int");
    assert!(error.message.contains("wrong nominal type"), "{error}");
}

fn function_result_ids(function: &Function) -> Vec<ValueId> {
    let mut ids = Vec::new();
    for block in &function.blocks {
        for instruction in &block.instructions {
            match instruction {
                Inst::Const { result, .. }
                | Inst::StringLiteral { result, .. }
                | Inst::LoadLocal { result, .. }
                | Inst::Unary { result, .. }
                | Inst::Binary { result, .. }
                | Inst::CheckedNumeric { result, .. }
                | Inst::Aggregate { result, .. }
                | Inst::Extract { result, .. }
                | Inst::ExtractVariant { result, .. }
                | Inst::DistinctWrap { result, .. }
                | Inst::DistinctUnwrap { result, .. }
                | Inst::Call { result, .. }
                | Inst::TaskCreate { result, .. }
                | Inst::TaskAwait { result, .. }
                | Inst::TaskCombinator { result, .. }
                | Inst::TimeSleep { result, .. }
                | Inst::HttpDefaults { result }
                | Inst::HttpOptions { result, .. }
                | Inst::HttpHeader { result, .. }
                | Inst::HttpWithHeader { result, .. }
                | Inst::HttpSessionOptions { result, .. }
                | Inst::HttpWithRedirectOrigin { result, .. }
                | Inst::HttpRequest { result, .. }
                | Inst::ProcessCall { result, .. }
                | Inst::HttpValue { result, .. }
                | Inst::HttpBody { result, .. }
                | Inst::HttpClose { result, .. }
                | Inst::HttpResponseHeaderValues { result, .. }
                | Inst::HttpResponseStatus { result, .. }
                | Inst::HttpSessionCreate { result, .. }
                | Inst::HttpStreamNext { result, .. }
                | Inst::HttpStreamStatus { result, .. }
                | Inst::HttpStreamHeaderValues { result, .. }
                | Inst::HttpStreamClose { result, .. }
                | Inst::HttpSessionClose { result, .. }
                | Inst::HttpServerValue { result, .. }
                | Inst::HttpServerStartTask { result, .. }
                | Inst::HttpServerStopTask { result, .. }
                | Inst::HttpServerRunTask { result, .. }
                | Inst::ConsolePrintInt { result, .. }
                | Inst::ConsolePrintString { result, .. }
                | Inst::TextCharCount { result, .. }
                | Inst::TextFromUtf8 { result, .. }
                | Inst::TextDecode { result, .. }
                | Inst::TextToUtf8 { result, .. }
                | Inst::TextSlice { result, .. }
                | Inst::RegexCompile { result, .. }
                | Inst::RegexIsMatch { result, .. }
                | Inst::RegexFind { result, .. }
                | Inst::RegexReplaceAll { result, .. }
                | Inst::HtmlParse { result, .. }
                | Inst::HtmlSelect { result, .. }
                | Inst::HtmlText { result, .. }
                | Inst::HtmlAttribute { result, .. }
                | Inst::ArrayEmpty { result, .. }
                | Inst::ArrayLen { result, .. }
                | Inst::ArrayGet { result, .. }
                | Inst::ArrayPush { result, .. }
                | Inst::ArraySet { result, .. }
                | Inst::ArraySlice { result, .. }
                | Inst::ArrayReverse { result, .. }
                | Inst::ArrayConcat { result, .. }
                | Inst::MapEmpty { result, .. }
                | Inst::MapLen { result, .. }
                | Inst::MapKeys { result, .. }
                | Inst::MapValues { result, .. }
                | Inst::MapEntries { result, .. }
                | Inst::MapEntryAt { result, .. }
                | Inst::MapGet { result, .. }
                | Inst::MapContainsKey { result, .. }
                | Inst::MapRemove { result, .. }
                | Inst::MapInsert { result, .. }
                | Inst::MapInsertUnique { result, .. }
                | Inst::FsOpen { result, .. }
                | Inst::FsRead { result, .. }
                | Inst::FsReadChunk { result, .. }
                | Inst::ResourceClose { result, .. }
                | Inst::FsWriteAtomic { result, .. }
                | Inst::EnvGet { result, .. }
                | Inst::EnvArgs { result }
                | Inst::PathNormalize { result, .. }
                | Inst::PathJoin { result, .. }
                | Inst::PathParent { result, .. }
                | Inst::PathFileName { result, .. }
                | Inst::PathExtension { result, .. }
                | Inst::PathStem { result, .. }
                | Inst::PathIsAbsolute { result, .. }
                | Inst::TimeMonotonicMs { result }
                | Inst::TimeUnixMs { result }
                | Inst::RandomSecureBytes { result, .. }
                | Inst::JsonParse { result, .. }
                | Inst::JsonDecode { result, .. }
                | Inst::JsonEncode { result, .. }
                | Inst::JsonBuild { result, .. }
                | Inst::JsonStringify { result, .. }
                | Inst::JsonField { result, .. }
                | Inst::JsonHasField { result, .. }
                | Inst::JsonArrayLen { result, .. }
                | Inst::JsonObjectLen { result, .. }
                | Inst::JsonObjectKeys { result, .. }
                | Inst::JsonArrayGet { result, .. }
                | Inst::JsonAsString { result, .. }
                | Inst::JsonAsInt { result, .. }
                | Inst::JsonAsBool { result, .. }
                | Inst::JsonAsFloat { result, .. }
                | Inst::JsonIsNull { result, .. }
                | Inst::TomlParse { result, .. }
                | Inst::TomlGetString { result, .. }
                | Inst::TomlGetInt { result, .. }
                | Inst::TomlGetBool { result, .. }
                | Inst::TomlApplySchema { result, .. }
                | Inst::TestAssertEqInt { result, .. }
                | Inst::TestAssertBool { result, .. }
                | Inst::SqliteCall { result, .. }
                | Inst::CompressCall { result, .. } => ids.push(*result),
                Inst::StoreLocal { .. } => {}
            }
        }
    }
    ids
}

fn closed_locals(function: &Function) -> Vec<LocalId> {
    let mut loads = BTreeMap::new();
    let mut closed = Vec::new();
    for block in &function.blocks {
        for instruction in &block.instructions {
            match instruction {
                Inst::LoadLocal { result, local } => {
                    loads.insert(*result, *local);
                }
                Inst::ResourceClose { resource, .. } => {
                    if let Some(local) = loads.get(resource) {
                        closed.push(*local);
                    }
                }
                _ => {}
            }
        }
    }
    closed
}

fn has_contiguous_function_values(function: &Function) -> bool {
    let ids = function_result_ids(function);
    ids.iter()
        .enumerate()
        .all(|(index, id)| id.as_u32() == index as u32)
}

fn single_function(
    signature: Signature,
    locals: Vec<Local>,
    instructions: Vec<Inst>,
    terminator: Terminator,
) -> Program {
    Program {
        types: TypeTable::default(),
        type_declarations: Vec::new(),
        functions: vec![Function {
            id: FunctionId::new(0),
            source_path: "src/main.sctt".to_owned(),
            module_path: "main".to_owned(),
            name: "main".to_owned(),
            is_async: false,
            async_frame: None,
            signature,
            params: Vec::new(),
            locals,
            entry: BlockId::new(0),
            blocks: vec![Block {
                id: BlockId::new(0),
                instructions,
                terminator,
            }],
        }],
    }
}

fn int_program() -> Program {
    single_function(
        Signature {
            parameters: Vec::new(),
            return_type: Type::Int,
        },
        Vec::new(),
        vec![Inst::Const {
            result: ValueId::new(0),
            value: Constant::Integer {
                value: 42,
                ty: Type::Int,
            },
        }],
        Terminator::Return(Some(ValueId::new(0))),
    )
}

#[test]
fn lowering_is_deterministic_and_preserves_calls() {
    let source = "\
fn add(left: Int, right: Int) -> Int {
    return left + right
}

fn main() -> Int {
    return add(20, 22)
}
";

    let first = lower_source(source);
    let second = lower_source(source);

    assert_eq!(first, second);
    assert_eq!(
        first
            .functions
            .iter()
            .map(|function| (function.id, function.name.as_str()))
            .collect::<Vec<_>>(),
        [(FunctionId::new(0), "add"), (FunctionId::new(1), "main"),]
    );
    assert_eq!(
        first
            .functions
            .iter()
            .map(|function| function.entry)
            .collect::<Vec<_>>(),
        [BlockId::new(0), BlockId::new(0)]
    );
    assert!(first.functions.iter().all(has_contiguous_function_values));
}

#[test]
fn map_remove_lowers_to_verified_persistent_map_instruction() {
    let program = lower_source(
        "\
import std.map as map
fn remove_one(m: Map<String, Int>, key: String) -> Map<String, Int> {
    return map.remove(m, key)
}
fn main() -> Unit {}
",
    );
    let remove_one = function(&program, "remove_one");

    assert!(
        remove_one
            .blocks
            .iter()
            .flat_map(|block| &block.instructions)
            .any(|instruction| matches!(instruction, Inst::MapRemove { .. }))
    );
    verify(&program).expect("Map removal preserves the verified Map type");
}

#[test]
fn map_keys_lowers_to_verified_managed_array_instruction() {
    let program = lower_source(
        "\
import std.map as map
fn keys(m: Map<String, Int>) -> Array<String> {
    return map.keys(m)
}
fn main() -> Unit {}
",
    );
    let keys = function(&program, "keys");
    assert!(matches!(
        program.types.kind(keys.signature.return_type),
        scatto_hir::TypeKind::Array(scatto_hir::Type::String)
    ));
    assert!(
        keys.blocks
            .iter()
            .flat_map(|block| &block.instructions)
            .any(|instruction| matches!(instruction, Inst::MapKeys { .. }))
    );
    verify(&program).expect("Map key copy preserves its exact Array key type");
}

#[test]
fn map_is_empty_lowers_to_map_length_and_integer_comparison() {
    let program = lower_source(
        "\
import std.map as map
fn is_empty(m: Map<String, Int>) -> Bool {
    return map.is_empty(m)
}
fn main() -> Unit {}
",
    );
    let is_empty = function(&program, "is_empty");
    let instructions = is_empty
        .blocks
        .iter()
        .flat_map(|block| &block.instructions)
        .collect::<Vec<_>>();

    assert_eq!(
        instructions
            .iter()
            .filter(|instruction| matches!(instruction, Inst::MapLen { .. }))
            .count(),
        1,
        "map.is_empty reads the logical length exactly once"
    );
    assert!(instructions.iter().any(|instruction| matches!(
        instruction,
        Inst::Binary {
            operator: BinaryOp::Equal,
            ..
        }
    )));
    assert!(instructions.iter().any(|instruction| matches!(
        instruction,
        Inst::Const {
            value: Constant::Integer {
                value: 0,
                ty: Type::Int,
            },
            ..
        }
    )));
    verify(&program).expect("Map emptiness lowers to existing verified operations");
}

#[test]
fn loops_mutation_and_branch_edges_form_a_verified_cfg() {
    let program = lower_source(
        "\
fn main() -> Int {
    let mut total = 0
    let mut index = 0
    while index < 3 {
        index = index + 1
        if index == 2 {
            continue
        }
        total = total + index
    }
    return total
}
",
    );
    let main = function(&program, "main");

    assert!(main.blocks.len() >= 6);
    assert!(
        main.blocks
            .iter()
            .any(|block| matches!(block.terminator, Terminator::Branch { .. }))
    );
    assert!(
        main.blocks
            .iter()
            .any(|block| matches!(block.terminator, Terminator::Goto(_)))
    );
    verify(&program).expect("control-flow MIR");
}

#[test]
fn short_circuit_condition_branches_directly_without_a_bool_temporary() {
    let program = lower_source(
        "\
fn choose(flag: Bool) -> Int {
    if flag && !false || false {
        return 1
    } else {
        return 2
    }
}
fn repeat(flag: Bool) -> Unit {
    while flag && !false {
        break
    }
}
",
    );
    let choose = function(&program, "choose");

    assert!(
        !choose
            .locals
            .iter()
            .any(|local| local.kind == LocalKind::Temporary && local.ty == Type::Bool)
    );
    assert!(
        choose
            .blocks
            .iter()
            .filter(|block| matches!(block.terminator, Terminator::Branch { .. }))
            .count()
            >= 2
    );
    assert!(!choose.blocks.iter().flat_map(|block| &block.instructions).any(
        |instruction| matches!(instruction, Inst::StoreLocal { local, .. }
            if choose.locals.iter().any(|candidate| candidate.id == *local && candidate.ty == Type::Bool))
    ));

    let repeat = function(&program, "repeat");
    assert!(
        !repeat
            .locals
            .iter()
            .any(|local| local.kind == LocalKind::Temporary && local.ty == Type::Bool)
    );
}

#[test]
fn logical_expression_context_still_materializes_a_bool_value() {
    let program = lower_source(
        "\
fn combine(left: Bool, right: Bool) -> Bool {
    return left && right
}
",
    );
    let combine = function(&program, "combine");

    assert!(
        combine
            .locals
            .iter()
            .any(|local| local.kind == LocalKind::Temporary && local.ty == Type::Bool)
    );
    assert!(combine.blocks.iter().flat_map(|block| &block.instructions).any(
        |instruction| matches!(instruction, Inst::StoreLocal { local, .. }
            if combine.locals.iter().any(|candidate| candidate.id == *local && candidate.ty == Type::Bool))
    ));
}

#[test]
fn short_circuit_condition_keeps_rhs_effects_on_the_selected_path() {
    let program = lower_source(
        "\
import std.io

fn side_effect() -> Bool effects [Console] {
    io.print_int(1)
    return true
}

fn choose(flag: Bool) -> Int effects [Console] {
    if flag && side_effect() {
        return 1
    } else {
        return 0
    }
}
",
    );
    let choose = function(&program, "choose");
    let call_block = choose
        .blocks
        .iter()
        .find(|block| {
            block
                .instructions
                .iter()
                .any(|instruction| matches!(instruction, Inst::Call { .. }))
        })
        .expect("RHS effect call block");
    let entry = choose.blocks.first().expect("entry block");
    let Terminator::Branch {
        then_block,
        else_block,
        ..
    } = entry.terminator
    else {
        panic!("condition starts with a branch")
    };

    assert_eq!(then_block, call_block.id);
    assert_ne!(else_block, call_block.id);
    assert!(
        !choose
            .locals
            .iter()
            .any(|local| local.kind == LocalKind::Temporary && local.ty == Type::Bool)
    );
}

#[test]
fn short_circuit_condition_skips_rhs_trap_on_the_short_path() {
    let program = lower_source(
        "\
fn choose(flag: Bool, divisor: Int) -> Int {
    if flag || 1 / divisor == 1 {
        return 1
    } else {
        return 0
    }
}
",
    );
    let choose = function(&program, "choose");
    let divide_block = choose
        .blocks
        .iter()
        .find(|block| {
            block.instructions.iter().any(|instruction| {
                matches!(
                    instruction,
                    Inst::Binary {
                        operator: BinaryOp::Divide,
                        ..
                    }
                )
            })
        })
        .expect("division by zero trap source in RHS");
    let entry = choose.blocks.first().expect("entry block");
    let Terminator::Branch {
        then_block,
        else_block,
        ..
    } = entry.terminator
    else {
        panic!("condition starts with a branch")
    };

    // `flag == true` goes directly to the body, while only the false edge
    // evaluates the RHS division that can trap for a zero divisor.
    assert_ne!(then_block, divide_block.id);
    assert_eq!(else_block, divide_block.id);
    assert!(
        !choose
            .locals
            .iter()
            .any(|local| local.kind == LocalKind::Temporary && local.ty == Type::Bool)
    );
}

#[test]
fn non_short_circuit_operators_keep_their_mir_operation() {
    let program = lower_source(
        "\
fn compare(left: Int, right: Int) -> Bool {
    return left <= right
}
",
    );
    let compare = function(&program, "compare");
    let operators: Vec<_> = compare
        .blocks
        .iter()
        .flat_map(|block| &block.instructions)
        .filter_map(|instruction| match instruction {
            Inst::Binary { operator, .. } => Some(*operator),
            _ => None,
        })
        .collect();

    assert_eq!(operators, [BinaryOp::LessEqual]);
}

#[test]
fn multiple_short_circuit_arguments_preserve_block_local_values() {
    let program = lower_source(
        "\
fn select(left: Bool, right: Bool) -> Int {
    if left && right {
        return 1
    } else {
        return 0
    }
}
fn main() -> Int {
    return select(true && true, false || true)
}
",
    );

    verify(&program).expect("short-circuit call arguments stay block-local");
}

#[test]
fn console_builtin_lowers_to_the_explicit_mir_operation() {
    let source = "\
import std.io

fn main() -> Unit effects [Console] {
    io.print_int(1)
}
";
    let analysis = analyze([ModuleSource::new("src/main.sctt", source)]);
    let checked = check(&analysis);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);

    let program = lower(&checked.program.expect("checked program")).expect("MIR lowering");
    verify(&program).expect("console MIR");

    assert!(program.functions.iter().any(|function| {
        function.blocks.iter().any(|block| {
            block
                .instructions
                .iter()
                .any(|instruction| matches!(instruction, Inst::ConsolePrintInt { .. }))
        })
    }));
}

#[test]
fn numeric_builtins_lower_to_checked_mir_operations() {
    let program = lower_source(
        "\
import std.num

fn main() -> Int {
    let added = num.checked_add(20, 22)
    let converted = num.to_i32(42)
    return match added {
        Ok(value) => match converted {
            Ok(_) => value,
            Err(_) => 0,
        },
        Err(_) => 0,
    }
}
",
    );
    let main = function(&program, "main");
    let operations: Vec<_> = main
        .blocks
        .iter()
        .flat_map(|block| &block.instructions)
        .filter_map(|instruction| match instruction {
            Inst::CheckedNumeric { operator, .. } => Some(*operator),
            _ => None,
        })
        .collect();

    assert_eq!(operations, [NumericOp::CheckedAdd, NumericOp::ToI32]);
}

#[test]
fn environment_get_lowers_to_a_verified_mir_operation() {
    let program = lower_source(
        "\
import std.env

fn main() -> Result<Option<String>, EnvError> effects [Env] {
    return env.get(\"APP_MODE\")
}
",
    );
    let main = function(&program, "main");
    assert!(main.blocks.iter().any(|block| {
        block
            .instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::EnvGet { .. }))
    }));
}

#[test]
fn environment_args_lowers_to_a_verified_managed_array_operation() {
    let program = lower_source(
        "\
import std.env

fn main() -> Array<String> effects [Env] {
    return env.args()
}
",
    );
    let main = function(&program, "main");
    assert!(main.blocks.iter().any(|block| {
        block
            .instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::EnvArgs { .. }))
    }));
}

#[test]
fn path_builtins_lower_to_verified_managed_result_operations() {
    let program = lower_source(
        "\
import std.path

fn normalize() -> Result<String, PathError> {
    return path.normalize(\"a/../b\")
}

fn parent() -> Result<Option<String>, PathError> {
    return path.parent(\"a/b\")
}

fn absolute() -> Result<Bool, PathError> {
    return path.is_absolute(\"/a\")
}
",
    );
    let instructions = program
        .functions
        .iter()
        .flat_map(|function| &function.blocks)
        .flat_map(|block| &block.instructions)
        .collect::<Vec<_>>();
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::PathNormalize { .. }))
    );
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::PathParent { .. }))
    );
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::PathIsAbsolute { .. }))
    );
}

#[test]
fn secure_random_lowers_to_verified_mir_with_closed_error_tags() {
    let program = lower_source(
        "\
import std.random

fn main() -> Int effects [Random] {
    return match random.secure_bytes(32) {
        Ok(_) => 1,
        Err(RandomError.Limit) => 2,
        Err(RandomError.Unavailable) => 3,
    }
}
",
    );
    let main = function(&program, "main");
    assert!(main.blocks.iter().any(|block| {
        block
            .instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::RandomSecureBytes { .. }))
    }));
}

#[test]
fn json_builtins_lower_to_verified_mir_operations() {
    let program = lower_source(
        "\
import std.json

fn inspect(value: Value) -> Result<Int, JsonError> {
    let field = json.field(value, \"n\")?
    let _text = json.as_string(field)?
    let _serialized = json.stringify(field)?
    let length = json.array_len(field)?
    let _members = json.object_len(field)?
    let _item = json.array_get(field, length)?
    let _bool = json.as_bool(field)?
    let _float = json.as_float(field)?
    let _null = json.is_null(field)
    return json.as_int(field)
}

fn parse(text: String) -> Result<Value, JsonError> {
    return json.parse(text)
}

fn keys(value: Value) -> Result<Array<String>, JsonError> {
    return json.object_keys(value)
}
",
    );
    let instructions = program
        .functions
        .iter()
        .flat_map(|function| &function.blocks)
        .flat_map(|block| &block.instructions)
        .collect::<Vec<_>>();
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::JsonParse { .. }))
    );
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::JsonStringify { .. }))
    );
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::JsonField { .. }))
    );
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::JsonArrayLen { .. }))
    );
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::JsonObjectLen { .. }))
    );
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::JsonObjectKeys { .. }))
    );
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::JsonArrayGet { .. }))
    );
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::JsonAsBool { .. }))
    );
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::JsonAsFloat { .. }))
    );
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::JsonIsNull { .. }))
    );
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::JsonAsString { .. }))
    );
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::JsonAsInt { .. }))
    );
}

#[test]
fn json_decode_lowers_concrete_result_and_roots_nested_target_layouts() {
    let program = lower_source(
        "\
import std.json

pub struct Box<T> {
    pub values: Array<T>,
}

fn decode_int(text: String) -> Result<Int, JsonError> {
    return json.decode<Int>(text)
}

fn decode_box(text: String) -> Result<Box<Int>, JsonError> {
    return json.decode<Box<Int>>(text)
}
",
    );
    let decode_int = function(&program, "decode_int");
    let decode = decode_int
        .blocks
        .iter()
        .flat_map(|block| &block.instructions)
        .find_map(|instruction| match instruction {
            Inst::JsonDecode {
                target,
                result_type,
                ..
            } => Some((*target, *result_type)),
            _ => None,
        })
        .expect("json.decode lowered to a typed MIR instruction");
    assert_eq!(decode, (Type::Int, Type::IntJsonResult));
    let decode_box = function(&program, "decode_box");
    let target = match program.types.kind(decode_box.signature.return_type) {
        scatto_hir::TypeKind::Result(target, Type::JsonError) => *target,
        other => panic!("expected Result<Box<Int>, JsonError>, got {other:?}"),
    };
    assert!(decode_box.blocks.iter().any(|block| {
        block.instructions.iter().any(|instruction| {
            matches!(
                instruction,
                Inst::JsonDecode {
                    target: actual_target,
                    result_type,
                    ..
                } if *actual_target == target && *result_type == decode_box.signature.return_type
            )
        })
    }));

    let mut nested = single_function(
        Signature {
            parameters: Vec::new(),
            return_type: Type::Unit,
        },
        Vec::new(),
        vec![Inst::StringLiteral {
            result: ValueId::new(0),
            value: "{}".to_owned(),
        }],
        Terminator::Return(None),
    );
    let array = nested.types.array(Type::Int);
    let target = nested.types.map(Type::String, array);
    let result_type = nested.types.result(target, Type::JsonError);
    nested.functions[0].blocks[0]
        .instructions
        .push(Inst::JsonDecode {
            result: ValueId::new(1),
            input: ValueId::new(0),
            target,
            result_type,
            profile: JsonDecodeProfile::Scatto,
        });
    verify(&nested).expect("nested container target and result layouts are collected");
}

#[test]
fn json_encode_lowers_the_exact_input_type_and_roots_nested_target_layouts() {
    let program = lower_source(
        "\
import std.json

pub struct Envelope<T> {
    pub items: Array<T>,
    pub labels: Map<String, T>,
}

fn encode_int(value: Int) -> Result<String, JsonError> {
    return json.encode<Int>(value)
}

fn encode_envelope(value: Envelope<Int>) -> Result<String, JsonError> {
    return json.encode<Envelope<Int>>(value)
}
",
    );

    for (name, expected_target) in [
        ("encode_int", Type::Int),
        (
            "encode_envelope",
            function(&program, "encode_envelope").signature.parameters[0],
        ),
    ] {
        let lowered = function(&program, name);
        let target = lowered
            .blocks
            .iter()
            .flat_map(|block| &block.instructions)
            .find_map(|instruction| match instruction {
                Inst::JsonEncode { target, .. } => Some(*target),
                _ => None,
            })
            .expect("json.encode lowered to a typed MIR instruction");
        assert_eq!(target, expected_target);
        assert_eq!(lowered.signature.parameters[0], target);
    }
    assert_eq!(
        function(&program, "encode_int").signature.return_type,
        Type::StringJsonResult
    );
    assert_eq!(
        function(&program, "encode_envelope").signature.return_type,
        Type::StringJsonResult
    );
}

#[test]
fn verifier_rejects_malformed_json_encode_operands_and_wire_types() {
    let wrong_input = single_function(
        Signature {
            parameters: Vec::new(),
            return_type: Type::Unit,
        },
        Vec::new(),
        vec![
            Inst::Const {
                result: ValueId::new(0),
                value: Constant::Integer {
                    value: 1,
                    ty: Type::Int,
                },
            },
            Inst::JsonEncode {
                result: ValueId::new(1),
                input: ValueId::new(0),
                target: Type::String,
                profile: JsonEncodeProfile::Scatto,
            },
        ],
        Terminator::Return(None),
    );
    assert!(
        verify(&wrong_input)
            .unwrap_err()
            .to_string()
            .contains("json.encode input type must match target")
    );

    let unsupported_target = single_function(
        Signature {
            parameters: Vec::new(),
            return_type: Type::Unit,
        },
        Vec::new(),
        vec![
            Inst::HttpDefaults {
                result: ValueId::new(0),
            },
            Inst::JsonEncode {
                result: ValueId::new(1),
                input: ValueId::new(0),
                target: Type::RequestOptions,
                profile: JsonEncodeProfile::Scatto,
            },
        ],
        Terminator::Return(None),
    );
    let error = verify(&unsupported_target).unwrap_err().to_string();
    assert!(error.contains("json.encode target"), "{error}");
    assert!(
        error.contains("no supported JSON representation"),
        "{error}"
    );
}

#[test]
fn verifier_rejects_malformed_json_decode_operands_and_wire_types() {
    let missing_input = single_function(
        Signature {
            parameters: Vec::new(),
            return_type: Type::Unit,
        },
        Vec::new(),
        vec![Inst::JsonDecode {
            result: ValueId::new(0),
            input: ValueId::new(99),
            target: Type::Int,
            result_type: Type::IntJsonResult,
            profile: JsonDecodeProfile::Scatto,
        }],
        Terminator::Return(None),
    );
    assert!(
        verify(&missing_input)
            .unwrap_err()
            .to_string()
            .contains("used before definition in this block")
    );

    let wrong_input = single_function(
        Signature {
            parameters: Vec::new(),
            return_type: Type::Unit,
        },
        Vec::new(),
        vec![
            Inst::Const {
                result: ValueId::new(0),
                value: Constant::Integer {
                    value: 1,
                    ty: Type::Int,
                },
            },
            Inst::JsonDecode {
                result: ValueId::new(1),
                input: ValueId::new(0),
                target: Type::Int,
                result_type: Type::IntJsonResult,
                profile: JsonDecodeProfile::Scatto,
            },
        ],
        Terminator::Return(None),
    );
    assert!(
        verify(&wrong_input)
            .unwrap_err()
            .to_string()
            .contains("json.decode input must be String")
    );

    let wrong_result = single_function(
        Signature {
            parameters: Vec::new(),
            return_type: Type::Unit,
        },
        Vec::new(),
        vec![
            Inst::StringLiteral {
                result: ValueId::new(0),
                value: "1".to_owned(),
            },
            Inst::JsonDecode {
                result: ValueId::new(1),
                input: ValueId::new(0),
                target: Type::Int,
                result_type: Type::StringJsonResult,
                profile: JsonDecodeProfile::Scatto,
            },
        ],
        Terminator::Return(None),
    );
    assert!(
        verify(&wrong_result)
            .unwrap_err()
            .to_string()
            .contains("json.decode result type must be Result<target, JsonError>")
    );

    let mut wrong_map_key = single_function(
        Signature {
            parameters: Vec::new(),
            return_type: Type::Unit,
        },
        Vec::new(),
        vec![Inst::StringLiteral {
            result: ValueId::new(0),
            value: "{}".to_owned(),
        }],
        Terminator::Return(None),
    );
    let target = wrong_map_key.types.map(Type::Int, Type::Int);
    let result_type = wrong_map_key.types.result(target, Type::JsonError);
    wrong_map_key.functions[0].blocks[0]
        .instructions
        .push(Inst::JsonDecode {
            result: ValueId::new(1),
            input: ValueId::new(0),
            target,
            result_type,
            profile: JsonDecodeProfile::Scatto,
        });
    assert!(
        verify(&wrong_map_key)
            .unwrap_err()
            .to_string()
            .contains("requires Map keys to be String")
    );

    for unsupported in [Type::HttpSession, Type::RequestOptions] {
        let mut program = single_function(
            Signature {
                parameters: Vec::new(),
                return_type: Type::Unit,
            },
            Vec::new(),
            vec![Inst::StringLiteral {
                result: ValueId::new(0),
                value: "null".to_owned(),
            }],
            Terminator::Return(None),
        );
        let result_type = program.types.result(unsupported, Type::JsonError);
        program.functions[0].blocks[0]
            .instructions
            .push(Inst::JsonDecode {
                result: ValueId::new(1),
                input: ValueId::new(0),
                target: unsupported,
                result_type,
                profile: JsonDecodeProfile::Scatto,
            });
        let error = verify(&program).unwrap_err().to_string();
        assert!(
            error.contains("no supported JSON representation"),
            "{error}"
        );
    }

    for ambiguous_index in 0..3 {
        let mut program = single_function(
            Signature {
                parameters: Vec::new(),
                return_type: Type::Unit,
            },
            Vec::new(),
            vec![Inst::StringLiteral {
                result: ValueId::new(0),
                value: "null".to_owned(),
            }],
            Terminator::Return(None),
        );
        let payload = match ambiguous_index {
            0 => Type::Unit,
            1 => Type::JsonValue,
            _ => program.types.option(Type::Int),
        };
        let target = program.types.option(payload);
        let result_type = program.types.result(target, Type::JsonError);
        program.functions[0].blocks[0]
            .instructions
            .push(Inst::JsonDecode {
                result: ValueId::new(1),
                input: ValueId::new(0),
                target,
                result_type,
                profile: JsonDecodeProfile::Scatto,
            });
        let error = verify(&program).unwrap_err().to_string();
        assert!(error.contains("wire-ambiguous Option"), "{error}");
    }

    let mut recursive = lower_source(
        "\
pub struct Recursive {
    pub next: Array<Recursive>,
}

fn main() -> Unit {}
",
    );
    let declaration = recursive
        .type_declarations
        .iter()
        .find(|declaration| declaration.name == "Recursive")
        .expect("recursive public declaration");
    let target = recursive
        .types
        .nominal_type(declaration.id)
        .expect("registered recursive nominal type");
    let result_type = recursive.types.result(target, Type::JsonError);
    let main = recursive
        .functions
        .iter_mut()
        .find(|function| function.name == "main")
        .expect("main function");
    main.blocks[0].instructions.extend([
        Inst::StringLiteral {
            result: ValueId::new(0),
            value: "{}".to_owned(),
        },
        Inst::JsonDecode {
            result: ValueId::new(1),
            input: ValueId::new(0),
            target,
            result_type,
            profile: JsonDecodeProfile::Scatto,
        },
    ]);
    let error = verify(&recursive).unwrap_err().to_string();
    assert!(error.contains("recursive type graph"), "{error}");

    for (source, declaration_name, expected) in [
        (
            "struct PrivateType { pub value: Int, }\nfn main() -> Unit {}\n",
            "PrivateType",
            "must be a public nominal type",
        ),
        (
            "pub struct PrivateField { value: Int, }\nfn main() -> Unit {}\n",
            "PrivateField",
            "must have only public fields",
        ),
    ] {
        let mut program = lower_source(source);
        let declaration = program
            .type_declarations
            .iter()
            .find(|declaration| declaration.name == declaration_name)
            .expect("nominal declaration");
        let target = program
            .types
            .nominal_type(declaration.id)
            .expect("registered nominal type");
        let result_type = program.types.result(target, Type::JsonError);
        let main = program
            .functions
            .iter_mut()
            .find(|function| function.name == "main")
            .expect("main function");
        main.blocks[0].instructions.extend([
            Inst::StringLiteral {
                result: ValueId::new(0),
                value: "{}".to_owned(),
            },
            Inst::JsonDecode {
                result: ValueId::new(1),
                input: ValueId::new(0),
                target,
                result_type,
                profile: JsonDecodeProfile::Scatto,
            },
        ]);
        let error = verify(&program).unwrap_err().to_string();
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn verifier_rejects_scatto_only_json_type_in_service_contract_profile() {
    let mut program = single_function(
        Signature {
            parameters: Vec::new(),
            return_type: Type::Unit,
        },
        Vec::new(),
        vec![Inst::StringLiteral {
            result: ValueId::new(0),
            value: "null".to_owned(),
        }],
        Terminator::Return(None),
    );
    let result_type = program.types.result(Type::Unit, Type::JsonError);
    program.functions[0].blocks[0]
        .instructions
        .push(Inst::JsonDecode {
            result: ValueId::new(1),
            input: ValueId::new(0),
            target: Type::Unit,
            result_type,
            profile: JsonDecodeProfile::ServiceRequest,
        });

    let error = verify(&program).unwrap_err().to_string();
    assert!(error.contains("ServiceContract profile"), "{error}");
    assert!(
        error.contains("no supported JSON representation"),
        "{error}"
    );
}

#[test]
fn lowering_rejects_non_unary_checked_json_decode_call() {
    let analysis = analyze([ModuleSource::new(
        "src/main.sctt",
        "import std.json\nfn main(text: String) -> Unit { let _value = json.decode<Int>(text) }\n",
    )]);
    let mut checked = check(&analysis)
        .program
        .expect("valid checked JSON decode call");
    let statement = &mut checked.modules[0].functions[0].body.statements[0];
    let CheckedStmt::Let { value, .. } = statement else {
        panic!("expected a local initialized by json.decode");
    };
    let span = value.span.clone();
    let CheckedExprKind::Call { target, arguments } = &mut value.kind else {
        panic!("expected a checked builtin call");
    };
    assert_eq!(
        *target,
        scatto_hir::CallTarget::Builtin(scatto_hir::BuiltinFunction::JsonDecode)
    );
    arguments.push(CheckedExpr {
        kind: CheckedExprKind::String("extra".to_owned()),
        ty: Type::String,
        span,
    });

    let error = lower(&checked).unwrap_err().to_string();
    assert!(
        error.contains("json.decode requires exactly one checked argument"),
        "{error}"
    );
}

#[test]
fn lowering_rejects_non_unary_checked_json_encode_call() {
    let analysis = analyze([ModuleSource::new(
        "src/main.sctt",
        "import std.json\nfn main(value: Int) -> Unit { let _text = json.encode<Int>(value) }\n",
    )]);
    let mut checked = check(&analysis)
        .program
        .expect("valid checked JSON encode call");
    let statement = &mut checked.modules[0].functions[0].body.statements[0];
    let CheckedStmt::Let { value, .. } = statement else {
        panic!("expected a local initialized by json.encode");
    };
    let span = value.span.clone();
    let CheckedExprKind::Call { target, arguments } = &mut value.kind else {
        panic!("expected a checked builtin call");
    };
    assert_eq!(
        *target,
        scatto_hir::CallTarget::Builtin(scatto_hir::BuiltinFunction::JsonEncode)
    );
    arguments.push(CheckedExpr {
        kind: CheckedExprKind::Int(0),
        ty: Type::Int,
        span,
    });

    let error = lower(&checked).unwrap_err().to_string();
    assert!(
        error.contains("json.encode requires exactly one checked argument"),
        "{error}"
    );
}

#[test]
fn toml_builtins_lower_to_typed_verified_mir_operations() {
    let program = lower_source(
        "\
import std.toml

fn parse(text: String) -> Result<TomlDocument, TomlError> {
    return toml.parse(text)
}

fn read_string(document: TomlDocument, path: String) -> Result<String, TomlError> {
    return toml.get_string(document, path)
}

fn read_int(document: TomlDocument, path: String) -> Result<Int, TomlError> {
    return toml.get_int(document, path)
}

fn read_bool(document: TomlDocument, path: String) -> Result<Bool, TomlError> {
    return toml.get_bool(document, path)
}

fn apply(document: TomlDocument, schema: String) -> Result<TomlDocument, TomlSchemaError> {
    return toml.apply_schema(document, schema)
}

fn inspect(error: TomlError) -> Int {
    return match error {
        TomlError.Syntax(offset) => offset,
        TomlError.Limit => 1,
        TomlError.InvalidPath => 2,
        TomlError.Missing => 3,
        TomlError.WrongType => 4,
    }
}

fn inspect_schema(error: TomlSchemaError) -> Int {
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
    let instructions = program
        .functions
        .iter()
        .flat_map(|function| &function.blocks)
        .flat_map(|block| &block.instructions)
        .collect::<Vec<_>>();
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::TomlParse { .. }))
    );
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::TomlGetString { .. }))
    );
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::TomlGetInt { .. }))
    );
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::TomlGetBool { .. }))
    );
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::TomlApplySchema { .. }))
    );
}

#[test]
fn test_assertions_lower_to_explicit_mir_operations() {
    let analysis = analyze_with_options(
        [ModuleSource::new(
            "tests/smoke.sctt",
            "\
import std.test

fn test_values() -> Unit {
    test.assert_eq_int(42, 42)
    test.assert_bool(true)
}
",
        )],
        AnalysisOptions { test_mode: true },
    );
    let checked = check(&analysis);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);

    let program = lower(&checked.program.expect("checked program")).expect("MIR lowering");
    verify(&program).expect("test assertion MIR");

    let instructions: Vec<_> = program.functions[0]
        .blocks
        .iter()
        .flat_map(|block| &block.instructions)
        .collect();
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::TestAssertEqInt { .. }))
    );
    assert!(
        instructions
            .iter()
            .any(|instruction| matches!(instruction, Inst::TestAssertBool { .. }))
    );
}

#[test]
fn verifier_rejects_invalid_function_and_block_ids() {
    let mut bad_function_id = int_program();
    bad_function_id.functions[0].id = FunctionId::new(1);
    assert!(
        verify(&bad_function_id)
            .unwrap_err()
            .to_string()
            .contains("function IDs must be contiguous")
    );

    let mut bad_block_id = int_program();
    bad_block_id.functions[0].blocks[0].id = BlockId::new(1);
    assert!(
        verify(&bad_block_id)
            .unwrap_err()
            .to_string()
            .contains("block IDs must be contiguous")
    );
}

#[test]
fn verifier_rejects_duplicate_values_and_uninitialized_loads() {
    let duplicate = single_function(
        Signature {
            parameters: Vec::new(),
            return_type: Type::Int,
        },
        Vec::new(),
        vec![
            Inst::Const {
                result: ValueId::new(0),
                value: Constant::Integer {
                    value: 1,
                    ty: Type::Int,
                },
            },
            Inst::Const {
                result: ValueId::new(0),
                value: Constant::Integer {
                    value: 2,
                    ty: Type::Int,
                },
            },
        ],
        Terminator::Return(Some(ValueId::new(0))),
    );
    assert!(
        verify(&duplicate)
            .unwrap_err()
            .to_string()
            .contains("defined more than once")
    );

    let local = Local {
        id: LocalId::new(0),
        name: Some("value".to_owned()),
        ty: Type::Int,
        kind: LocalKind::Let,
    };
    let uninitialized = single_function(
        Signature {
            parameters: Vec::new(),
            return_type: Type::Int,
        },
        vec![local],
        vec![Inst::LoadLocal {
            result: ValueId::new(0),
            local: LocalId::new(0),
        }],
        Terminator::Return(Some(ValueId::new(0))),
    );
    assert!(
        verify(&uninitialized)
            .unwrap_err()
            .to_string()
            .contains("uninitialized local")
    );
}

#[test]
fn verifier_rejects_values_crossing_block_edges() {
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
                parameters: Vec::new(),
                return_type: Type::Bool,
            },
            params: Vec::new(),
            locals: Vec::new(),
            entry: BlockId::new(0),
            blocks: vec![
                Block {
                    id: BlockId::new(0),
                    instructions: vec![Inst::Const {
                        result: ValueId::new(0),
                        value: Constant::Bool(true),
                    }],
                    terminator: Terminator::Branch {
                        condition: ValueId::new(0),
                        then_block: BlockId::new(1),
                        else_block: BlockId::new(2),
                    },
                },
                Block {
                    id: BlockId::new(1),
                    instructions: Vec::new(),
                    terminator: Terminator::Return(Some(ValueId::new(0))),
                },
                Block {
                    id: BlockId::new(2),
                    instructions: vec![Inst::Const {
                        result: ValueId::new(1),
                        value: Constant::Bool(false),
                    }],
                    terminator: Terminator::Return(Some(ValueId::new(1))),
                },
            ],
        }],
    };

    assert!(
        verify(&program)
            .unwrap_err()
            .to_string()
            .contains("used before definition in this block")
    );
}

#[test]
fn verifier_rejects_wrong_json_operand_types() {
    let parse = single_function(
        Signature {
            parameters: Vec::new(),
            return_type: Type::Unit,
        },
        Vec::new(),
        vec![
            Inst::Const {
                result: ValueId::new(0),
                value: Constant::Integer {
                    value: 1,
                    ty: Type::Int,
                },
            },
            Inst::JsonParse {
                result: ValueId::new(1),
                input: ValueId::new(0),
            },
        ],
        Terminator::Return(None),
    );
    assert!(
        verify(&parse)
            .unwrap_err()
            .to_string()
            .contains("json.parse input must be String")
    );

    let stringify = single_function(
        Signature {
            parameters: Vec::new(),
            return_type: Type::Unit,
        },
        Vec::new(),
        vec![
            Inst::StringLiteral {
                result: ValueId::new(0),
                value: "{}".to_owned(),
            },
            Inst::JsonStringify {
                result: ValueId::new(1),
                value: ValueId::new(0),
            },
        ],
        Terminator::Return(None),
    );
    assert!(
        verify(&stringify)
            .unwrap_err()
            .to_string()
            .contains("json.stringify value must be Value")
    );

    let field_name = single_function(
        Signature {
            parameters: Vec::new(),
            return_type: Type::Unit,
        },
        Vec::new(),
        vec![
            Inst::StringLiteral {
                result: ValueId::new(0),
                value: "{}".to_owned(),
            },
            Inst::JsonParse {
                result: ValueId::new(1),
                input: ValueId::new(0),
            },
            Inst::ExtractVariant {
                result: ValueId::new(2),
                base: ValueId::new(1),
                tag: 1,
                index: 0,
            },
            Inst::Const {
                result: ValueId::new(3),
                value: Constant::Integer {
                    value: 1,
                    ty: Type::Int,
                },
            },
            Inst::JsonField {
                result: ValueId::new(4),
                value: ValueId::new(2),
                name: ValueId::new(3),
            },
        ],
        Terminator::Return(None),
    );
    let field_error = verify(&field_name).unwrap_err().to_string();
    assert!(
        field_error.contains("json.field name must be String"),
        "{field_error}"
    );

    for (instruction, message) in [
        (
            Inst::JsonAsString {
                result: ValueId::new(1),
                value: ValueId::new(0),
            },
            "json.as_string value must be Value",
        ),
        (
            Inst::JsonAsInt {
                result: ValueId::new(1),
                value: ValueId::new(0),
            },
            "json.as_int value must be Value",
        ),
    ] {
        let program = single_function(
            Signature {
                parameters: Vec::new(),
                return_type: Type::Unit,
            },
            Vec::new(),
            vec![
                Inst::StringLiteral {
                    result: ValueId::new(0),
                    value: "{}".to_owned(),
                },
                instruction,
            ],
            Terminator::Return(None),
        );
        assert!(verify(&program).unwrap_err().to_string().contains(message));
    }
}

#[test]
fn verifier_checks_json_build_shape_and_result_type() {
    let valid = single_function(
        Signature {
            parameters: Vec::new(),
            return_type: Type::Unit,
        },
        Vec::new(),
        vec![Inst::JsonBuild {
            result: ValueId::new(0),
            operation: JsonBuildOperation::Null,
            arguments: Vec::new(),
        }],
        Terminator::Return(None),
    );
    verify(&valid).expect("zero-argument constructor has a verified JSON result");

    let wrong_arity = single_function(
        Signature {
            parameters: Vec::new(),
            return_type: Type::Unit,
        },
        Vec::new(),
        vec![Inst::JsonBuild {
            result: ValueId::new(0),
            operation: JsonBuildOperation::Null,
            arguments: vec![ValueId::new(99)],
        }],
        Terminator::Return(None),
    );
    let arity_error = verify(&wrong_arity).unwrap_err().to_string();
    assert!(
        arity_error.contains("expects 0 argument(s), found 1"),
        "{arity_error}"
    );

    let wrong_type = single_function(
        Signature {
            parameters: Vec::new(),
            return_type: Type::Unit,
        },
        Vec::new(),
        vec![
            Inst::Const {
                result: ValueId::new(0),
                value: Constant::Integer {
                    value: 1,
                    ty: Type::Int,
                },
            },
            Inst::JsonBuild {
                result: ValueId::new(1),
                operation: JsonBuildOperation::Bool,
                arguments: vec![ValueId::new(0)],
            },
        ],
        Terminator::Return(None),
    );
    let type_error = verify(&wrong_type).unwrap_err().to_string();
    assert!(
        type_error.contains("argument must be Bool, found I64"),
        "{type_error}"
    );
}

#[test]
fn verifier_rejects_wrong_types_returns_branches_and_targets() {
    let mut wrong_return = int_program();
    wrong_return.functions[0].signature.return_type = Type::Bool;
    assert!(
        verify(&wrong_return)
            .unwrap_err()
            .to_string()
            .contains("return type mismatch")
    );

    let wrong_branch = single_function(
        Signature {
            parameters: Vec::new(),
            return_type: Type::Unit,
        },
        Vec::new(),
        vec![Inst::Const {
            result: ValueId::new(0),
            value: Constant::Integer {
                value: 1,
                ty: Type::Int,
            },
        }],
        Terminator::Branch {
            condition: ValueId::new(0),
            then_block: BlockId::new(0),
            else_block: BlockId::new(0),
        },
    );
    assert!(
        verify(&wrong_branch)
            .unwrap_err()
            .to_string()
            .contains("branch condition is not Bool")
    );

    let mut bad_target = int_program();
    bad_target.functions[0].blocks[0].terminator = Terminator::Goto(BlockId::new(1));
    assert!(
        verify(&bad_target)
            .unwrap_err()
            .to_string()
            .contains("missing block 1")
    );
}

#[test]
fn verifier_rejects_unreachable_blocks() {
    let mut program = int_program();
    program.functions[0].blocks.push(Block {
        id: BlockId::new(1),
        instructions: Vec::new(),
        terminator: Terminator::Trap(TrapCode::InternalUnreachable),
    });

    assert!(
        verify(&program)
            .unwrap_err()
            .to_string()
            .contains("unreachable MIR block")
    );
}

#[test]
fn verifier_rejects_wrong_call_arity() {
    let callee = Function {
        id: FunctionId::new(0),
        source_path: "src/main.sctt".to_owned(),
        module_path: "main".to_owned(),
        name: "id".to_owned(),
        is_async: false,
        async_frame: None,
        signature: Signature {
            parameters: vec![Type::Int],
            return_type: Type::Int,
        },
        params: vec![LocalId::new(0)],
        locals: vec![Local {
            id: LocalId::new(0),
            name: Some("value".to_owned()),
            ty: Type::Int,
            kind: LocalKind::Parameter,
        }],
        entry: BlockId::new(0),
        blocks: vec![Block {
            id: BlockId::new(0),
            instructions: vec![Inst::LoadLocal {
                result: ValueId::new(0),
                local: LocalId::new(0),
            }],
            terminator: Terminator::Return(Some(ValueId::new(0))),
        }],
    };
    let caller = Function {
        id: FunctionId::new(1),
        source_path: "src/main.sctt".to_owned(),
        module_path: "main".to_owned(),
        name: "main".to_owned(),
        is_async: false,
        async_frame: None,
        signature: Signature {
            parameters: Vec::new(),
            return_type: Type::Unit,
        },
        params: Vec::new(),
        locals: Vec::new(),
        entry: BlockId::new(0),
        blocks: vec![Block {
            id: BlockId::new(0),
            instructions: vec![Inst::Call {
                result: ValueId::new(0),
                function: FunctionId::new(0),
                arguments: Vec::new(),
            }],
            terminator: Terminator::Return(None),
        }],
    };
    let program = Program {
        types: TypeTable::default(),
        type_declarations: Vec::new(),
        functions: vec![callee, caller],
    };

    assert!(
        verify(&program)
            .unwrap_err()
            .to_string()
            .contains("argument count")
    );
}

#[test]
fn verified_programs_define_each_block_once() {
    let program = lower_source(
        "\
fn choose(flag: Bool) -> Int {
    if flag || false {
        return 1
    } else {
        return 2
    }
}
",
    );
    let choose = function(&program, "choose");
    let ids: BTreeSet<_> = choose.blocks.iter().map(|block| block.id).collect();

    assert_eq!(ids.len(), choose.blocks.len());
    verify(&program).expect("verified branch program");
}

#[test]
fn verifier_enforces_task_creation_await_and_async_call_boundaries() {
    let source = "\
async fn increment(value: Int) -> Int {
    return value + 1
}
async fn main() -> Unit effects [Task] {
    let seed = 41
    let task = increment(seed)
    let _value = await task
}
";

    let mut wrong_arity = lower_source(source);
    let mut changed = false;
    for instruction in wrong_arity.functions[1]
        .blocks
        .iter_mut()
        .flat_map(|block| block.instructions.iter_mut())
    {
        if let Inst::TaskCreate { arguments, .. } = instruction {
            arguments.clear();
            changed = true;
            break;
        }
    }
    assert!(changed, "async call must lower to TaskCreate");
    assert!(
        verify(&wrong_arity)
            .unwrap_err()
            .to_string()
            .contains("task argument count")
    );

    let mut wrong_payload = lower_source(source);
    let mut changed = false;
    for instruction in wrong_payload.functions[1]
        .blocks
        .iter_mut()
        .flat_map(|block| block.instructions.iter_mut())
    {
        if let Inst::TaskCreate { payload, .. } = instruction {
            *payload = Type::Int;
            changed = true;
            break;
        }
    }
    assert!(changed, "async call must lower to TaskCreate");
    assert!(
        verify(&wrong_payload)
            .unwrap_err()
            .to_string()
            .contains("task payload has no aggregate layout")
    );

    let mut wrong_await = lower_source(source);
    let seed = wrong_await.functions[1]
        .locals
        .iter()
        .find(|local| local.name.as_deref() == Some("seed"))
        .expect("seed local")
        .id;
    let resume_block = wrong_await.functions[1]
        .async_frame
        .as_ref()
        .expect("main async frame")
        .resume_points[0]
        .block;
    let block = wrong_await.functions[1]
        .blocks
        .iter_mut()
        .find(|block| block.id == resume_block)
        .expect("resume block");
    let Inst::LoadLocal { local, .. } = &mut block.instructions[0] else {
        panic!("resume block must start with a task reload");
    };
    *local = seed;
    assert!(
        verify(&wrong_await)
            .unwrap_err()
            .to_string()
            .contains("TaskAwait operand is not a Task")
    );

    let mut direct_call = lower_source(source);
    let mut changed = false;
    for instruction in direct_call.functions[1]
        .blocks
        .iter_mut()
        .flat_map(|block| block.instructions.iter_mut())
    {
        if let Inst::TaskCreate {
            result,
            function,
            arguments,
            ..
        } = instruction
        {
            *instruction = Inst::Call {
                result: *result,
                function: *function,
                arguments: arguments.clone(),
            };
            changed = true;
            break;
        }
    }
    assert!(changed, "async call must lower to TaskCreate");
    assert!(
        verify(&direct_call)
            .unwrap_err()
            .to_string()
            .contains("direct call targets an async function")
    );
}

#[test]
fn using_bindings_close_in_reverse_order_on_return() {
    let program = lower_source(
        "\
import std.fs

fn close_both() -> Result<Unit, FsError> effects [FileRead] {
    using _first = fs.open(\"first.txt\")?
    using _second = fs.open(\"second.txt\")?
    return Ok(())
}
",
    );
    let function = function(&program, "close_both");
    let names = |local: LocalId| {
        function
            .locals
            .get(local.as_u32() as usize)
            .and_then(|local| local.name.clone())
            .expect("named local")
    };

    let closes = closed_locals(function);
    assert!(closes.len() >= 2);
    assert_eq!(
        closes
            .into_iter()
            .rev()
            .take(2)
            .rev()
            .map(names)
            .collect::<Vec<_>>(),
        ["_second", "_first"]
    );
}

#[test]
fn early_loop_exits_emit_using_cleanup() {
    let program = lower_source(
        "\
import std.fs

fn loop_cleanup(flag: Bool) -> Result<Unit, FsError> effects [FileRead] {
    while flag {
        using _item = fs.open(\"item.txt\")?
        if flag {
            continue
        } else {
            break
        }
    }
    return Ok(())
}
",
    );
    let function = function(&program, "loop_cleanup");
    let item = function
        .locals
        .iter()
        .find(|local| local.name.as_deref() == Some("_item"))
        .expect("using local");
    let closes = closed_locals(function);

    assert_eq!(closes.iter().filter(|local| **local == item.id).count(), 2);
}

#[test]
fn question_mark_error_edge_and_return_both_close_using_binding() {
    let program = lower_source(
        "\
import std.fs

fn propagate() -> Result<Unit, FsError> effects [FileRead] {
    using file = fs.open(\"input.txt\")?
    let chunk = fs.read_chunk(file, 4)?
    let _copy = chunk
    return Ok(())
}
",
    );
    let function = function(&program, "propagate");
    let file = function
        .locals
        .iter()
        .find(|local| local.name.as_deref() == Some("file"))
        .expect("using local");
    let closes = closed_locals(function);

    assert!(closes.iter().filter(|local| **local == file.id).count() >= 2);
    verify(&program).expect("verified cleanup paths");
}

#[test]
fn verifier_rejects_tampered_or_missing_async_frames() {
    let source = "\
async fn delayed(value: Int) -> Int {
    return value
}
async fn main() -> Unit effects [Task] {
    let task = delayed(41)
    let _value = await task
}
";
    let mut tampered = lower_source(source);
    tampered.functions[0]
        .async_frame
        .as_mut()
        .expect("async frame")
        .fields[0]
        .offset = 1;
    assert!(
        verify(&tampered)
            .unwrap_err()
            .to_string()
            .contains("async frame description does not match")
    );

    let mut resume_tamper = lower_source(source);
    resume_tamper.functions[1]
        .async_frame
        .as_mut()
        .expect("main async frame")
        .resume_points[0]
        .instruction = 1;
    assert!(
        verify(&resume_tamper)
            .unwrap_err()
            .to_string()
            .contains("async resume point must start its block")
    );

    let mut missing = lower_source(source);
    missing.functions[0].async_frame = None;
    assert!(
        verify(&missing)
            .unwrap_err()
            .to_string()
            .contains("async function has no frame description")
    );

    let mut invalid_payload = lower_source(source);
    invalid_payload.functions[0]
        .async_frame
        .as_mut()
        .expect("async frame")
        .payload = Type::Int;
    assert!(
        verify(&invalid_payload)
            .unwrap_err()
            .to_string()
            .contains("async frame cannot be recomputed")
    );
}

#[test]
fn verifier_rejects_async_frame_alignment_outside_the_abi() {
    let source = "\
async fn delayed(value: Int) -> Int {
    return value
}
async fn main() -> Unit effects [Task] {
    let task = delayed(41)
    let _value = await task
}
";
    let mut invalid = lower_source(source);
    invalid.functions[0]
        .async_frame
        .as_mut()
        .expect("async frame")
        .align = 128;

    assert!(
        verify(&invalid)
            .unwrap_err()
            .to_string()
            .contains("async frame alignment is outside the runtime ABI")
    );
}

#[test]
fn async_loops_lower_to_empty_checkpoint_blocks_before_the_condition() {
    let program = lower_source(
        "\
async fn spin() -> Unit {
    let mut index = 0
    while index < 3 {
        index = index + 1
    }
}

fn main() -> Unit {
}
",
    );
    let spin = function(&program, "spin");
    let checkpoint = spin
        .blocks
        .iter()
        .find(|block| matches!(block.terminator, Terminator::Checkpoint { .. }))
        .expect("async loop checkpoint");

    assert!(checkpoint.instructions.is_empty());
    let Terminator::Checkpoint { next, cleanup } = &checkpoint.terminator else {
        panic!("checkpoint terminator");
    };
    assert!(cleanup.is_empty());
    let condition = spin
        .blocks
        .iter()
        .find(|block| block.id == *next)
        .expect("condition block");
    assert!(matches!(condition.terminator, Terminator::Branch { .. }));
    assert!(
        spin.async_frame
            .as_ref()
            .expect("async frame")
            .resume_points
            .iter()
            .any(|point| point.block == checkpoint.id)
    );
}

#[test]
fn async_loop_with_a_live_using_binding_checkpoints_with_cleanup() {
    let program = lower_source(
        "\
import std.fs

async fn consume() -> Result<Unit, FsError> effects [FileRead] {
    using file = fs.open(\"input.txt\")?
    let mut index = 0
    while index < 1 {
        index = index + 1
        let _chunk = fs.read_chunk(file, 1)?
    }
    return Ok(())
}

fn main() -> Unit {
}
",
    );
    let consume = function(&program, "consume");
    let checkpoint = consume
        .blocks
        .iter()
        .find_map(|block| match &block.terminator {
            Terminator::Checkpoint { cleanup, .. } => Some(cleanup),
            _ => None,
        })
        .expect("checkpoint");
    let file = consume
        .locals
        .iter()
        .find(|local| local.name.as_deref() == Some("file"))
        .expect("file local");
    assert_eq!(checkpoint, &[file.id]);
}

#[test]
fn async_loop_checkpoint_cleanup_uses_reverse_lexical_order() {
    let program = lower_source(
        "\
import std.fs

async fn consume() -> Result<Unit, FsError> effects [FileRead] {
    using first = fs.open(\"first.txt\")?
    using second = fs.open(\"second.txt\")?
    let mut index = 0
    while index < 1 {
        index = index + 1
        let _first_chunk = fs.read_chunk(first, 1)?
        let _second_chunk = fs.read_chunk(second, 1)?
    }
    return Ok(())
}

fn main() -> Unit {
}
",
    );
    let consume = function(&program, "consume");
    let checkpoint = consume
        .blocks
        .iter()
        .find_map(|block| match &block.terminator {
            Terminator::Checkpoint { cleanup, .. } => Some(cleanup),
            _ => None,
        })
        .expect("checkpoint");
    let first = consume
        .locals
        .iter()
        .find(|local| local.name.as_deref() == Some("first"))
        .expect("first local");
    let second = consume
        .locals
        .iter()
        .find(|local| local.name.as_deref() == Some("second"))
        .expect("second local");
    assert_eq!(checkpoint, &[second.id, first.id]);
}

#[test]
fn async_loop_checkpoint_cleanup_crosses_nested_scopes_in_reverse_order() {
    let program = lower_source(
        "\
import std.fs

async fn consume() -> Result<Unit, FsError> effects [FileRead] {
    using _outer = fs.open(\"outer.txt\")?
    if true {
        using _inner = fs.open(\"inner.txt\")?
        let mut index = 0
        while index < 1 {
            index = index + 1
        }
    }
    return Ok(())
}

fn main() -> Unit {
}
",
    );
    let consume = function(&program, "consume");
    let checkpoint = consume
        .blocks
        .iter()
        .find_map(|block| match &block.terminator {
            Terminator::Checkpoint { cleanup, .. } => Some(cleanup),
            _ => None,
        })
        .expect("checkpoint");
    let outer = consume
        .locals
        .iter()
        .find(|local| local.name.as_deref() == Some("_outer"))
        .expect("outer local");
    let inner = consume
        .locals
        .iter()
        .find(|local| local.name.as_deref() == Some("_inner"))
        .expect("inner local");
    assert_eq!(checkpoint, &[inner.id, outer.id]);
}

#[test]
fn verifier_rejects_checkpoints_outside_async_functions_and_nonempty_blocks() {
    let program = lower_source(
        "\
async fn spin() -> Unit {
    let mut index = 0
    while index < 1 {
        index = index + 1
    }
}

fn main() -> Unit {
    let mut index = 0
    while index < 1 {
        index = index + 1
    }
}
",
    );

    let mut sync_checkpoint = program.clone();
    let next = sync_checkpoint
        .functions
        .iter()
        .find(|function| function.name == "main")
        .and_then(|function| {
            function
                .blocks
                .iter()
                .find_map(|block| match block.terminator {
                    Terminator::Goto(next) => Some(next),
                    _ => None,
                })
        })
        .expect("sync loop successor");
    let main = sync_checkpoint
        .functions
        .iter_mut()
        .find(|function| function.name == "main")
        .expect("main function");
    main.blocks[main.entry.as_u32() as usize].terminator = Terminator::Checkpoint {
        next,
        cleanup: Vec::new(),
    };
    assert!(
        verify(&sync_checkpoint)
            .unwrap_err()
            .to_string()
            .contains("checkpoint terminator is only valid in an async function")
    );

    let mut nonempty_checkpoint = program;
    let spin = nonempty_checkpoint
        .functions
        .iter_mut()
        .find(|function| function.name == "spin")
        .expect("spin function");
    let next_value = function_result_ids(spin)
        .into_iter()
        .map(|value| value.as_u32())
        .max()
        .unwrap_or(0)
        + 1;
    let checkpoint = spin
        .blocks
        .iter_mut()
        .find(|block| matches!(block.terminator, Terminator::Checkpoint { .. }))
        .expect("checkpoint block");
    checkpoint.instructions.push(Inst::Const {
        result: ValueId::new(next_value),
        value: Constant::Unit,
    });
    assert!(
        verify(&nonempty_checkpoint)
            .unwrap_err()
            .to_string()
            .contains("async checkpoint block must be empty")
    );
}

#[test]
fn verifier_rejects_invalid_checkpoint_cleanup() {
    let with_resource = lower_source(
        "\
import std.fs

async fn consume() -> Result<Unit, FsError> effects [FileRead] {
    using file = fs.open(\"input.txt\")?
    let mut index = 0
    while index < 1 {
        index = index + 1
        let _chunk = fs.read_chunk(file, 1)?
    }
    return Ok(())
}

fn main() -> Unit {
}
",
    );
    let file_local = function(&with_resource, "consume")
        .locals
        .iter()
        .find(|local| local.name.as_deref() == Some("file"))
        .expect("file local")
        .id;

    let mut missing = with_resource.clone();
    set_checkpoint_cleanup(&mut missing, "consume", vec![LocalId::new(9999)]);
    assert!(
        verify(&missing)
            .unwrap_err()
            .to_string()
            .contains("checkpoint cleanup references missing local")
    );

    let mut duplicate = with_resource.clone();
    set_checkpoint_cleanup(&mut duplicate, "consume", vec![file_local, file_local]);
    assert!(
        verify(&duplicate)
            .unwrap_err()
            .to_string()
            .contains("checkpoint repeats cleanup local")
    );

    let without_resource = lower_source(
        "\
async fn spin() -> Unit {
    let mut active = true
    while active {
        active = false
    }
}

fn main() -> Unit {
}
",
    );
    let boolean_local = function(&without_resource, "spin")
        .locals
        .iter()
        .find(|local| local.name.as_deref() == Some("active"))
        .expect("active local")
        .id;
    let mut wrong_type = without_resource;
    set_checkpoint_cleanup(&mut wrong_type, "spin", vec![boolean_local]);
    assert!(
        verify(&wrong_type)
            .unwrap_err()
            .to_string()
            .contains("checkpoint cleanup local")
            && verify(&wrong_type)
                .unwrap_err()
                .to_string()
                .contains("has no reviewed close path")
    );

    let late_resource = lower_source(
        "\
import std.fs

async fn consume() -> Result<Unit, FsError> effects [FileRead] {
    let mut index = 0
    while index < 1 {
        index = index + 1
    }
    using file = fs.open(\"input.txt\")?
    let _chunk = fs.read_chunk(file, 1)?
    return Ok(())
}

fn main() -> Unit {
}
",
    );
    let late_file = function(&late_resource, "consume")
        .locals
        .iter()
        .find(|local| local.name.as_deref() == Some("file"))
        .expect("late file local")
        .id;
    let mut uninitialized = late_resource;
    set_checkpoint_cleanup(&mut uninitialized, "consume", vec![late_file]);
    assert!(
        verify(&uninitialized)
            .unwrap_err()
            .to_string()
            .contains("checkpoint cleanup uses uninitialized local")
    );
}

fn set_checkpoint_cleanup(program: &mut Program, function_name: &str, cleanup: Vec<LocalId>) {
    let function = program
        .functions
        .iter_mut()
        .find(|function| function.name == function_name)
        .expect("cleanup function");
    let checkpoint = function
        .blocks
        .iter_mut()
        .find(|block| matches!(block.terminator, Terminator::Checkpoint { .. }))
        .expect("checkpoint block");
    let Terminator::Checkpoint { next, .. } = checkpoint.terminator else {
        unreachable!("checkpoint selected");
    };
    checkpoint.terminator = Terminator::Checkpoint { next, cleanup };
}

#[test]
fn verifier_rejects_replayed_instructions_and_multiple_awaits_in_a_resume_block() {
    let source = "\
async fn delayed(value: Int) -> Int {
    return value
}
async fn main() -> Unit effects [Task] {
    let task = delayed(41)
    let _value = await task
}
";

    let mut replay = lower_source(source);
    let resume_block = replay.functions[1]
        .async_frame
        .as_ref()
        .expect("main async frame")
        .resume_points[0]
        .block;
    let next_value = function_result_ids(&replay.functions[1])
        .into_iter()
        .map(|value| value.as_u32())
        .max()
        .unwrap_or(0)
        + 1;
    replay.functions[1]
        .blocks
        .iter_mut()
        .find(|block| block.id == resume_block)
        .expect("resume block")
        .instructions
        .insert(
            0,
            Inst::Const {
                result: ValueId::new(next_value),
                value: Constant::Unit,
            },
        );
    assert!(
        verify(&replay)
            .unwrap_err()
            .to_string()
            .contains("async resume block must begin with a task reload and await")
    );

    let mut multiple = lower_source(source);
    let resume_block = multiple.functions[1]
        .async_frame
        .as_ref()
        .expect("main async frame")
        .resume_points[0]
        .block;
    let next_value = function_result_ids(&multiple.functions[1])
        .into_iter()
        .map(|value| value.as_u32())
        .max()
        .unwrap_or(0)
        + 1;
    let block = multiple.functions[1]
        .blocks
        .iter_mut()
        .find(|block| block.id == resume_block)
        .expect("resume block");
    let (task, destination) = block
        .instructions
        .iter()
        .find_map(|instruction| match instruction {
            Inst::TaskAwait {
                task, destination, ..
            } => Some((*task, *destination)),
            _ => None,
        })
        .expect("task await");
    block.instructions.insert(
        1,
        Inst::TaskAwait {
            result: ValueId::new(next_value),
            task,
            destination,
        },
    );
    assert!(
        verify(&multiple)
            .unwrap_err()
            .to_string()
            .contains("async block contains more than one resume point")
    );
}
