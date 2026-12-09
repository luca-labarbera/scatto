use scatto_abi::process_bridge::*;
use scatto_hir::{ModuleSource, ProcessErrorVariant, Type, analyze};
use scatto_mir::{Inst, Layouts, Program, TaskCombinator, lower, verify};
use scatto_types::check;

fn process_mir() -> Program {
    let source = r#"import std.process
import std.task

async fn request() -> Result<String, (ProcessError, Int, String)> effects [Process, Task] {
    let pending = process.call("worker", "hash", "echo", "{}", 200)
    return await pending
}

async fn timed() -> Result<Result<String, (ProcessError, Int, String)>, TaskError> effects [Process, Task] {
    return await task.timeout(process.call("worker", "hash", "echo", "{}", 200), 10)
}
"#;
    let analysis = analyze([ModuleSource::new("src/main.sctt", source)]);
    let checked = check(&analysis);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    lower(&checked.program.expect("checked program")).expect("std.process MIR")
}

#[test]
fn process_call_lowers_through_await_and_timeout() {
    let mir = process_mir();
    verify(&mir).expect("std.process MIR verification");

    for (name, is_timeout) in [("request", false), ("timed", true)] {
        let mut instructions = mir
            .functions
            .iter()
            .find(|function| function.name == name)
            .expect(name)
            .blocks
            .iter()
            .flat_map(|block| &block.instructions);
        assert!(
            instructions
                .clone()
                .any(|inst| matches!(inst, Inst::ProcessCall { .. }))
        );
        assert!(instructions.any(|inst| match inst {
            Inst::TaskCombinator {
                combinator: TaskCombinator::Timeout,
                ..
            } => is_timeout,
            Inst::TaskAwait { .. } => !is_timeout,
            _ => false,
        }));
    }
}

#[test]
fn verifier_checks_process_call_operands() {
    let mut mir = process_mir();
    let arguments = mir
        .functions
        .iter_mut()
        .flat_map(|function| &mut function.blocks)
        .flat_map(|block| &mut block.instructions)
        .find_map(|inst| match inst {
            Inst::ProcessCall { arguments, .. } => Some(arguments),
            _ => None,
        })
        .expect("process.call");
    arguments[4] = arguments[3];
    let error = verify(&mir).expect_err("String timeout must be rejected");
    assert_eq!(error.message, "process.call operand has the wrong type");
}

#[test]
fn process_result_layout_and_tags_match_runtime_abi() {
    let mir = process_mir();
    let layouts = Layouts::new(&mir).expect("layouts");
    let result = Type::ProcessCallResult;
    let detail = Type::ProcessErrorDetail;
    let detail_offset = layouts
        .variant_field_offset(result, 0, 0)
        .expect("Err offset");
    assert_eq!(
        layouts.variant_field_offset(result, 1, 0),
        Some(PROCESS_RESULT_PAYLOAD_OFFSET)
    );
    assert_eq!(detail_offset, PROCESS_RESULT_PAYLOAD_OFFSET);
    assert_eq!(
        detail_offset + layouts.field_offset(detail, 1).expect("status offset"),
        PROCESS_ERROR_STATUS_OFFSET
    );
    assert_eq!(
        detail_offset + layouts.field_offset(detail, 2).expect("detail offset"),
        PROCESS_ERROR_DETAIL_OFFSET
    );
    assert_eq!(
        layouts.layout(result).expect("result layout").size(),
        PROCESS_RESULT_SIZE
    );
    assert_eq!(
        layouts
            .layout(Type::ProcessTaskPayload)
            .expect("task payload layout")
            .size(),
        PROCESS_TASK_PAYLOAD_SIZE
    );
    assert_eq!(layouts.field_offset(Type::ProcessTaskPayload, 0), Some(0));
    assert_eq!(
        layouts.field_offset(Type::ProcessTaskPayload, 1),
        Some(PROCESS_TASK_CONTEXT_OFFSET)
    );
    assert_eq!(
        ProcessErrorVariant::ALL.map(ProcessErrorVariant::index),
        [
            PROCESS_DENIED,
            PROCESS_INVALID_REQUEST,
            PROCESS_LIMIT,
            PROCESS_TIMEOUT,
            PROCESS_CANCELLED,
            PROCESS_PROTOCOL,
            PROCESS_SPAWN,
            PROCESS_EXIT,
            PROCESS_REMOTE,
        ]
    );
}
