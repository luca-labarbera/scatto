use scatto_effects::Effect;
use scatto_hir::{BuiltinFunction, CallTarget, HirExprKind, HirStmt, ModuleSource, analyze};

#[test]
fn std_time_sleep_resolves_as_a_direct_await_only_builtin() {
    let analysis = analyze([ModuleSource::new(
        "src/main.sctt",
        "import std.time\n\
         async fn main() -> Unit effects [Clock, Task] {\n\
             let _result = await time.sleep(25)\n\
         }\n",
    )]);

    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let main = analysis.modules[0]
        .functions
        .iter()
        .find(|function| function.name == "main")
        .expect("main function");
    let HirStmt::Let { value, .. } = &main.body.statements[0] else {
        panic!("expected let binding");
    };
    let HirExprKind::Await(operand) = &value.kind else {
        panic!("expected await expression");
    };
    let HirExprKind::Call {
        target: Some(CallTarget::Builtin(BuiltinFunction::TimeSleep)),
        arguments,
        ..
    } = &operand.kind
    else {
        panic!("expected time.sleep builtin call");
    };

    assert_eq!(arguments.len(), 1);
    assert_eq!(
        BuiltinFunction::from_member(BuiltinFunction::TimeSleep.module(), "sleep"),
        Some(BuiltinFunction::TimeSleep)
    );
    assert_eq!(
        BuiltinFunction::TimeSleep.parameter_types(),
        &[scatto_hir::Type::Int]
    );
    assert_eq!(
        BuiltinFunction::TimeSleep.effects(),
        &[Effect::Clock, Effect::Task]
    );
}
