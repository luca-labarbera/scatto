use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::generator::{GeneratedProject, Workload, edit_interface, edit_leaf, source_hash};
use crate::platform::{
    directory_size, file_size, git_identity, host_info, run_measured, timestamp, toolchains,
};
use crate::report::{
    CaseReport, HostReport, MetricsReport, PhaseReport, Profile, Report, SampleReport,
};

const BENCH_TIMINGS_ENV: &str = "SCATTO_BENCH_TIMINGS_PATH";

#[derive(Debug, Clone)]
pub struct CaseDefinition {
    pub id: &'static str,
    pub description: &'static str,
}

#[derive(Debug, Clone)]
pub struct BenchConfig {
    pub profile: Profile,
    pub scatto: PathBuf,
    pub runner_id: String,
    pub selected: Vec<String>,
    pub keep: bool,
}

struct RunContext {
    root: PathBuf,
    scatto: PathBuf,
    runtime: PathBuf,
    target: String,
    run_root: PathBuf,
    metrics: PathBuf,
    profile: Profile,
}

#[derive(Debug, Clone, Copy)]
struct SamplePlan {
    warmups: usize,
    samples: usize,
    timeout: Duration,
}

struct Invocation {
    measured: crate::platform::Measured,
    timing: Option<Value>,
}

pub fn available_cases() -> Vec<CaseDefinition> {
    [
        ("startup", "release compiler process startup"),
        ("w0-check", "scalar hello check"),
        ("w0-build-cold", "scalar hello cold native build"),
        ("w0-build-warm", "scalar hello warm executable-cache hit"),
        ("w0-run", "scalar hello executable startup"),
        ("w1-1k-check", "1k generated dependency-free source check"),
        ("w1-1k-build", "1k generated source cold native build"),
        ("w1-10k-check", "10k generated dependency-free source check"),
        ("w1-10k-build", "10k generated source cold native build"),
        (
            "w1-100k-check",
            "100k generated dependency-free source check",
        ),
        ("w2-noop", "100-module DAG warm no-op build"),
        ("w2-leaf-edit", "100-module DAG leaf edit rebuild"),
        (
            "w2-interface-edit",
            "100-module DAG public-layout edit rebuild",
        ),
        (
            "w3-generic-check",
            "50 generic declarations and instances check",
        ),
        (
            "w3-generic-run",
            "generic workload native build and execution",
        ),
        ("w3-budget-check", "adversarial generic budget E2020 check"),
        (
            "w4-data-run",
            "managed data, text and JSON workload native execution",
        ),
        (
            "w4-gc-stress-run",
            "same W4 workload with collection before every managed allocation",
        ),
        ("cmp-rust-compile", "equivalent Rust hello compile"),
        ("cmp-rust-run", "equivalent Rust hello executable startup"),
        ("cmp-go-compile", "equivalent Go hello compile"),
        ("cmp-go-run", "equivalent Go hello executable startup"),
    ]
    .into_iter()
    .map(|(id, description)| CaseDefinition { id, description })
    .collect()
}

pub fn run_selected(config: BenchConfig) -> Result<Report, String> {
    if !config.scatto.is_file() {
        return Err(format!(
            "Scatto executable does not exist: {}",
            config.scatto.display()
        ));
    }
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let runtime = ensure_runtime(&root)?;
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let run_root = root
        .join("benches/tmp")
        .join(format!("run-{}-{unique}", std::process::id()));
    let metrics = run_root.join("metrics");
    fs::create_dir_all(&metrics).map_err(|error| error.to_string())?;
    let target = scatto_target(&config.scatto)?;
    let host = host_info(&config.runner_id);
    let ctx = RunContext {
        root: root.clone(),
        scatto: config
            .scatto
            .canonicalize()
            .map_err(|error| error.to_string())?,
        runtime,
        target,
        run_root: run_root.clone(),
        metrics,
        profile: config.profile,
    };
    let selected = if config.selected.is_empty() {
        available_cases()
            .into_iter()
            .map(|case| case.id.to_owned())
            .collect::<Vec<_>>()
    } else {
        config.selected
    };
    let mut cases = Vec::new();
    for id in selected {
        if !available_cases().iter().any(|case| case.id == id) {
            return Err(format!("unknown benchmark case `{id}`"));
        }
        let mut case = run_case(&ctx, &id);
        let toolchain_bytes = file_size(&ctx.scatto)
            .unwrap_or(0)
            .saturating_add(file_size(&ctx.runtime).unwrap_or(0));
        case.metrics.toolchain_bytes = Some(toolchain_bytes);
        case.metrics.packages_bytes = Some(0);
        if case.samples.iter().any(|sample| {
            sample
                .phases
                .as_ref()
                .is_some_and(|phases| phases.link.is_some())
        }) {
            case.warnings.push(
                "RSS is the wrapped compiler process peak; linker child peak is not summed"
                    .to_owned(),
            );
        }
        if case.status == "failed" {
            eprintln!(
                "scatto-bench: {} failed: {}",
                case.id,
                case.reason.as_deref().unwrap_or("")
            );
        } else if case.status == "unsupported" {
            eprintln!(
                "scatto-bench: {} unsupported: {}",
                case.id,
                case.reason.as_deref().unwrap_or("")
            );
        }
        cases.push(case);
    }
    if !config.keep {
        let _ = fs::remove_dir_all(&run_root);
    } else {
        eprintln!("scatto-bench: kept {}", run_root.display());
    }
    Ok(Report {
        schema_version: 1,
        revision: git_identity(&root),
        timestamp: timestamp(),
        host: HostReport {
            os: host.os,
            arch: host.arch,
            cpu: host.cpu,
            ram_bytes: host.ram_bytes,
            power_mode: host.power_mode,
            runner_id: host.runner_id,
        },
        profile: ctx.profile,
        seed: 0x5ca770,
        toolchains: toolchains(&root),
        compiler: Some(crate::platform::compiler_provenance(&root, &ctx.scatto)),
        cases,
    })
}

fn run_case(ctx: &RunContext, id: &str) -> CaseReport {
    match id {
        "startup" => run_scatto_command_case(
            ctx,
            id,
            None,
            Some(&["--version"]),
            false,
            Some("scatto 0.1.0"),
        ),
        "w0-check" => run_workload_command_case(
            ctx,
            id,
            Workload::Hello,
            &["check"],
            CacheState::Other,
            Expectation::CheckSuccess,
        ),
        "w0-build-cold" => run_workload_command_case(
            ctx,
            id,
            Workload::Hello,
            &["build"],
            CacheState::Cold,
            Expectation::BuildSuccess,
        ),
        "w0-build-warm" => run_workload_command_case(
            ctx,
            id,
            Workload::Hello,
            &["build"],
            CacheState::WarmNoop,
            Expectation::BuildSuccess,
        ),
        "w0-run" => run_native_executable_case(
            ctx,
            id,
            Workload::Hello,
            &[],
            "native executable process startup and execution",
            vec!["compiler build is excluded from the timed run".to_owned()],
        ),
        "w1-1k-check" => run_workload_command_case(
            ctx,
            id,
            Workload::ModuleLines(1_000),
            &["check"],
            CacheState::Other,
            Expectation::CheckSuccess,
        ),
        "w1-1k-build" => run_workload_command_case(
            ctx,
            id,
            Workload::ModuleLines(1_000),
            &["build"],
            CacheState::Cold,
            Expectation::BuildSuccess,
        ),
        "w1-10k-check" => run_workload_command_case(
            ctx,
            id,
            Workload::ModuleLines(10_000),
            &["check"],
            CacheState::Other,
            Expectation::CheckSuccess,
        ),
        "w1-10k-build" => run_workload_command_case(
            ctx,
            id,
            Workload::ModuleLines(10_000),
            &["build"],
            CacheState::Cold,
            Expectation::BuildSuccess,
        ),
        "w1-100k-check" => run_workload_command_case(
            ctx,
            id,
            Workload::ModuleLines(100_000),
            &["check"],
            CacheState::Other,
            Expectation::CheckSuccess,
        ),
        "w2-noop" => run_workload_command_case(
            ctx,
            id,
            Workload::Dag,
            &["build"],
            CacheState::WarmNoop,
            Expectation::BuildSuccess,
        ),
        "w2-leaf-edit" => run_edit_case(ctx, id, EditKind::Leaf),
        "w2-interface-edit" => run_edit_case(ctx, id, EditKind::Interface),
        "w3-generic-check" => run_workload_command_case(
            ctx,
            id,
            Workload::Generic,
            &["check"],
            CacheState::Other,
            Expectation::CheckSuccess,
        ),
        "w3-generic-run" => run_workload_run_case(ctx, id),
        "w3-budget-check" => run_workload_command_case(
            ctx,
            id,
            Workload::GenericBudget,
            &["check", "--json"],
            CacheState::Other,
            Expectation::CheckE2020,
        ),
        "w4-data-run" => run_native_executable_case(
            ctx,
            id,
            Workload::DataJson,
            &[],
            "native managed data/text/JSON execution with build excluded",
            vec!["compiler build is excluded from the timed run".to_owned()],
        ),
        "w4-gc-stress-run" => run_native_executable_case(
            ctx,
            id,
            Workload::DataJson,
            &[("SCATTO_GC_STRESS", "1")],
            "native managed data/text/JSON execution with collection before every allocation",
            vec![
                "compiler build is excluded from the timed run".to_owned(),
                "GC-stress timing is a correctness safety condition, not a normal throughput comparison"
                    .to_owned(),
            ],
        ),
        "cmp-rust-compile" => run_tool_case(ctx, id, Tool::Rust, ToolPhase::Compile),
        "cmp-rust-run" => run_tool_case(ctx, id, Tool::Rust, ToolPhase::Run),
        "cmp-go-compile" => run_tool_case(ctx, id, Tool::Go, ToolPhase::Compile),
        "cmp-go-run" => run_tool_case(ctx, id, Tool::Go, ToolPhase::Run),
        _ => unsupported_case(id, "case is not implemented"),
    }
}

#[derive(Debug, Clone, Copy)]
enum CacheState {
    Cold,
    WarmNoop,
    Other,
}

impl CacheState {
    fn report_name(self) -> &'static str {
        match self {
            Self::Cold => "cold_artifacts",
            Self::WarmNoop => "warm_noop",
            Self::Other => "other",
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Expectation {
    CheckSuccess,
    CheckE2020,
    BuildSuccess,
}

fn run_workload_command_case(
    ctx: &RunContext,
    id: &str,
    workload: Workload,
    args: &[&str],
    cache_state: CacheState,
    expectation: Expectation,
) -> CaseReport {
    let project_root = ctx.run_root.join(id);
    let project = match workload.generate(&project_root) {
        Ok(project) => project,
        Err(error) => return unsupported_case(id, &format!("cannot generate workload: {error}")),
    };
    let plan = sample_plan(ctx.profile, id);
    let mut home = project_root.join("home");
    let mut samples = Vec::new();
    let mut warnings = Vec::new();
    if matches!(cache_state, CacheState::WarmNoop) {
        let _ = clear_build_state(&project_root, &home);
        let warmup = invoke_scatto(ctx, &project, args, &mut home, plan.timeout);
        if !correct_sample(&warmup.measured, &project, expectation, &project_root) {
            return failed_case(
                id,
                &project,
                format!("warmup failed: {}", output_excerpt(&warmup.measured)),
            );
        }
        for _ in 0..plan.warmups.saturating_sub(1) {
            let _ = invoke_scatto(ctx, &project, args, &mut home, plan.timeout);
        }
    } else if matches!(cache_state, CacheState::Cold) {
        let _ = clear_build_state(&project_root, &home);
    }
    for _ in 0..plan.samples {
        if matches!(cache_state, CacheState::Cold) {
            let _ = clear_build_state(&project_root, &home);
        }
        let invocation = invoke_scatto(ctx, &project, args, &mut home, plan.timeout);
        let sample = sample_from_measured(&invocation, &project, expectation, &project_root);
        samples.push(sample);
    }
    if plan.samples < comparison_sample_floor(ctx.profile) {
        warnings.push(format!(
            "sample count {} is below the full-profile floor; p95 is limited",
            plan.samples
        ));
    }
    finalize_case(
        id,
        &ctx.target,
        &project,
        "scatto",
        args.iter().map(|arg| (*arg).to_owned()).collect(),
        cache_state.report_name(),
        "process wall time plus /usr/bin/time CPU/RSS; compiler phases from production build",
        samples,
        warnings,
        &project_root,
        &home,
    )
}

fn run_edit_case(ctx: &RunContext, id: &str, kind: EditKind) -> CaseReport {
    let project_root = ctx.run_root.join(id);
    let project = match Workload::Dag.generate(&project_root) {
        Ok(project) => project,
        Err(error) => return unsupported_case(id, &format!("cannot generate workload: {error}")),
    };
    let mut home = project_root.join("home");
    let plan = sample_plan(ctx.profile, id);
    let initial = invoke_scatto(ctx, &project, &["build"], &mut home, plan.timeout);
    if !correct_sample(
        &initial.measured,
        &project,
        Expectation::BuildSuccess,
        &project_root,
    ) {
        return failed_case(
            id,
            &project,
            format!(
                "initial build failed: {}",
                output_excerpt(&initial.measured)
            ),
        );
    }
    let mut samples = Vec::new();
    for sample_index in 0..plan.samples {
        let edit = match kind {
            EditKind::Leaf => edit_leaf(&project, sample_index as u64 + 2),
            EditKind::Interface => edit_interface(&project, sample_index as u64),
        };
        if let Err(error) = edit {
            return failed_case(id, &project, format!("cannot apply edit: {error}"));
        }
        let invocation = invoke_scatto(ctx, &project, &["build"], &mut home, plan.timeout);
        samples.push(sample_from_measured(
            &invocation,
            &project,
            Expectation::BuildSuccess,
            &project_root,
        ));
    }
    let mut warnings = vec![
        "HIR and type checking remain whole-package; this is not a partial-check measurement"
            .to_owned(),
    ];
    if plan.samples < comparison_sample_floor(ctx.profile) {
        warnings.push(format!(
            "sample count {} is below the full-profile floor; p95 is limited",
            plan.samples
        ));
    }
    finalize_case(
        id,
        &ctx.target,
        &project,
        "scatto",
        vec!["build".to_owned()],
        "warm_edit",
        "process wall time plus phase timings for a real source edit",
        samples,
        warnings,
        &project_root,
        &home,
    )
}

#[derive(Debug, Clone, Copy)]
enum EditKind {
    Leaf,
    Interface,
}

fn run_scatto_command_case(
    ctx: &RunContext,
    id: &str,
    project: Option<&GeneratedProject>,
    args: Option<&[&str]>,
    _cold: bool,
    expected_stdout: Option<&str>,
) -> CaseReport {
    let project_root = project
        .map(|project| project.root.clone())
        .unwrap_or_else(|| ctx.run_root.join("startup"));
    let _ = fs::create_dir_all(&project_root);
    let plan = sample_plan(ctx.profile, id);
    let mut samples = Vec::new();
    let home = project_root.join("home");
    for _ in 0..plan.warmups {
        let envs = base_env(&home, &ctx.runtime);
        let _ = run_measured(
            &ctx.root,
            &ctx.scatto,
            &args
                .unwrap_or(&[])
                .iter()
                .map(|arg| (*arg).to_owned())
                .collect::<Vec<_>>(),
            &project_root,
            &envs,
            plan.timeout,
            &ctx.metrics,
        );
    }
    for _ in 0..plan.samples {
        let envs = base_env(&home, &ctx.runtime);
        let measured = match run_measured(
            &ctx.root,
            &ctx.scatto,
            &args
                .unwrap_or(&[])
                .iter()
                .map(|arg| (*arg).to_owned())
                .collect::<Vec<_>>(),
            &project_root,
            &envs,
            plan.timeout,
            &ctx.metrics,
        ) {
            Ok(measured) => measured,
            Err(error) => return unsupported_case(id, &error),
        };
        let correct = measured.status_code == Some(0)
            && expected_stdout.is_none_or(|expected| {
                String::from_utf8_lossy(&measured.stdout).trim() == expected
            });
        samples.push(sample_report(&measured, correct, None, None));
    }
    let project_for_report = project.cloned().unwrap_or_else(|| GeneratedProject {
        root: project_root.clone(),
        manifest: String::new(),
        sources: BTreeMap::new(),
        expected_stdout: String::new(),
        expected_check_code: None,
    });
    finalize_case(
        id,
        &ctx.target,
        &project_for_report,
        "scatto",
        args.unwrap_or(&[])
            .iter()
            .map(|arg| (*arg).to_owned())
            .collect(),
        "other",
        "full process wall time",
        samples,
        Vec::new(),
        &project_root,
        &home,
    )
}

fn run_native_executable_case(
    ctx: &RunContext,
    id: &str,
    workload: Workload,
    environment: &[(&str, &str)],
    scope: &str,
    warnings: Vec<String>,
) -> CaseReport {
    let project_root = ctx.run_root.join(id);
    let project = match workload.generate(&project_root) {
        Ok(project) => project,
        Err(error) => return unsupported_case(id, &format!("cannot generate workload: {error}")),
    };
    let mut home = project_root.join("home");
    let plan = sample_plan(ctx.profile, id);
    let build = invoke_scatto(ctx, &project, &["build"], &mut home, plan.timeout);
    if !correct_sample(
        &build.measured,
        &project,
        Expectation::BuildSuccess,
        &project_root,
    ) {
        return failed_case(
            id,
            &project,
            format!(
                "build before run failed: {}",
                output_excerpt(&build.measured)
            ),
        );
    }
    let artifact = project_root.join("dist/program");
    let mut samples = Vec::new();
    for _ in 0..plan.warmups {
        let mut envs = base_env(&home, &ctx.runtime);
        for (name, value) in environment {
            envs.insert(OsString::from(*name), OsString::from(*value));
        }
        let _ = run_measured(
            &ctx.root,
            &artifact,
            &[],
            &project_root,
            &envs,
            plan.timeout,
            &ctx.metrics,
        );
    }
    for _ in 0..plan.samples {
        let mut envs = base_env(&home, &ctx.runtime);
        for (name, value) in environment {
            envs.insert(OsString::from(*name), OsString::from(*value));
        }
        let measured = match run_measured(
            &ctx.root,
            &artifact,
            &[],
            &project_root,
            &envs,
            plan.timeout,
            &ctx.metrics,
        ) {
            Ok(measured) => measured,
            Err(error) => return unsupported_case(id, &error),
        };
        let correct = measured.status_code == Some(0)
            && String::from_utf8_lossy(&measured.stdout) == project.expected_stdout;
        samples.push(sample_report(&measured, correct, None, None));
    }
    finalize_case(
        id,
        &ctx.target,
        &project,
        "scatto",
        Vec::new(),
        "warm_noop",
        scope,
        samples,
        warnings,
        &project_root,
        &home,
    )
}

fn run_workload_run_case(ctx: &RunContext, id: &str) -> CaseReport {
    let project_root = ctx.run_root.join(id);
    let project = match Workload::Generic.generate(&project_root) {
        Ok(project) => project,
        Err(error) => return unsupported_case(id, &format!("cannot generate workload: {error}")),
    };
    let mut home = project_root.join("home");
    let plan = sample_plan(ctx.profile, id);
    let mut samples = Vec::new();
    for _ in 0..plan.warmups {
        let _ = invoke_scatto(ctx, &project, &["run"], &mut home, plan.timeout);
    }
    for _ in 0..plan.samples {
        let invocation = invoke_scatto(ctx, &project, &["run"], &mut home, plan.timeout);
        let correct = invocation.measured.status_code == Some(0)
            && String::from_utf8_lossy(&invocation.measured.stdout) == project.expected_stdout;
        samples.push(sample_from_timing(
            &invocation.measured,
            correct,
            invocation.timing.as_ref(),
        ));
    }
    finalize_case(
        id,
        &ctx.target,
        &project,
        "scatto",
        vec!["run".to_owned()],
        "warm_noop",
        "process wall time for build/cache lookup plus native execution",
        samples,
        Vec::new(),
        &project_root,
        &home,
    )
}

#[derive(Debug, Clone, Copy)]
enum Tool {
    Rust,
    Go,
}

#[derive(Debug, Clone, Copy)]
enum ToolPhase {
    Compile,
    Run,
}

fn run_tool_case(ctx: &RunContext, id: &str, tool: Tool, phase: ToolPhase) -> CaseReport {
    let directory = ctx.run_root.join(id);
    let (project, program, compile_args, version) = match comparison_project(&directory, tool) {
        Ok(prepared) => prepared,
        Err(error) => return unsupported_case(id, &error.to_string()),
    };
    if Command::new(version).arg("version").output().is_err() {
        return unsupported_case(id, &format!("{version} is not installed"));
    }
    let plan = sample_plan(ctx.profile, id);
    let rustc = if matches!(tool, Tool::Rust) {
        "rustc"
    } else {
        "go"
    };
    let envs = base_tool_env(&directory);
    let compile_once = || {
        run_measured(
            &ctx.root,
            rustc,
            &compile_args,
            &directory,
            &envs,
            plan.timeout,
            &ctx.metrics,
        )
    };
    let mut samples = Vec::new();
    match phase {
        ToolPhase::Compile => {
            for _ in 0..plan.samples {
                let _ = fs::remove_file(&program);
                let measured = match compile_once() {
                    Ok(measured) => measured,
                    Err(error) => return unsupported_case(id, &error),
                };
                let correct = measured.status_code == Some(0) && program.is_file();
                samples.push(sample_report(&measured, correct, None, None));
            }
        }
        ToolPhase::Run => {
            let _ = fs::remove_file(&program);
            let compiled = match compile_once() {
                Ok(measured) => measured,
                Err(error) => return unsupported_case(id, &error),
            };
            if compiled.status_code != Some(0) || !program.is_file() {
                return failed_case(
                    id,
                    &project,
                    format!("comparison compile failed: {}", output_excerpt(&compiled)),
                );
            }
            for _ in 0..plan.warmups {
                let _ = run_measured(
                    &ctx.root,
                    &program,
                    &[],
                    &directory,
                    &envs,
                    plan.timeout,
                    &ctx.metrics,
                );
            }
            for _ in 0..plan.samples {
                let measured = match run_measured(
                    &ctx.root,
                    &program,
                    &[],
                    &directory,
                    &envs,
                    plan.timeout,
                    &ctx.metrics,
                ) {
                    Ok(measured) => measured,
                    Err(error) => return unsupported_case(id, &error),
                };
                let correct = measured.status_code == Some(0)
                    && String::from_utf8_lossy(&measured.stdout).trim() == "42";
                samples.push(sample_report(&measured, correct, None, None));
            }
        }
    }
    let tool_name = match tool {
        Tool::Rust => "rust",
        Tool::Go => "go",
    };
    let mut case = finalize_case(
        id,
        &ctx.target,
        &project,
        tool_name,
        compile_args,
        "other",
        match phase {
            ToolPhase::Compile => "full compiler process including native driver",
            ToolPhase::Run => "native executable startup and execution",
        },
        samples,
        Vec::new(),
        &directory,
        &directory.join("home"),
    );
    case.metrics.binary_bytes = file_size(&program);
    case
}

fn comparison_project(
    directory: &Path,
    tool: Tool,
) -> std::io::Result<(GeneratedProject, PathBuf, Vec<String>, &'static str)> {
    fs::create_dir_all(directory)?;
    let (source_name, source_text, compile_args, version) = match tool {
        Tool::Rust => (
            "hello.rs",
            "fn main() { println!(\"42\"); }\n",
            vec![
                "-O".to_owned(),
                directory.join("hello.rs").display().to_string(),
                "-o".to_owned(),
                directory.join("hello").display().to_string(),
            ],
            "rustc",
        ),
        Tool::Go => (
            "main.go",
            "package main\nimport \"fmt\"\nfunc main() { fmt.Println(42) }\n",
            vec![
                "build".to_owned(),
                "-o".to_owned(),
                directory.join("hello").display().to_string(),
                directory.join("main.go").display().to_string(),
            ],
            "go",
        ),
    };
    let source = directory.join(source_name);
    fs::write(&source, source_text)?;
    let program = directory.join("hello");
    let project = GeneratedProject {
        root: directory.to_path_buf(),
        manifest: String::new(),
        sources: BTreeMap::from([(
            PathBuf::from("cmp").join(source_name),
            source_text.to_owned(),
        )]),
        expected_stdout: "42\n".to_owned(),
        expected_check_code: None,
    };
    Ok((project, program, compile_args, version))
}

fn invoke_scatto(
    ctx: &RunContext,
    project: &GeneratedProject,
    args: &[&str],
    home: &mut Path,
    timeout: Duration,
) -> Invocation {
    let timing_path = ctx.metrics.join(format!(
        "build-{}-{}.json",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let _ = fs::create_dir_all(home.join("tmp"));
    let mut envs = base_env(home, &ctx.runtime);
    envs.insert(
        OsString::from(BENCH_TIMINGS_ENV),
        timing_path.clone().into_os_string(),
    );
    let measured = run_measured(
        &ctx.root,
        &ctx.scatto,
        &args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>(),
        &project.root,
        &envs,
        timeout,
        &ctx.metrics,
    )
    .unwrap_or_else(|error| crate::platform::Measured {
        status_code: None,
        timed_out: false,
        elapsed: Duration::ZERO,
        stdout: Vec::new(),
        stderr: error.into_bytes(),
        cpu_ms: None,
        peak_rss_bytes: None,
    });
    let timing = read_timing_file(&timing_path);
    let _ = fs::remove_file(timing_path);
    Invocation { measured, timing }
}

fn sample_from_measured(
    invocation: &Invocation,
    project: &GeneratedProject,
    expectation: Expectation,
    project_root: &Path,
) -> SampleReport {
    let correct = correct_sample(&invocation.measured, project, expectation, project_root);
    sample_from_timing(&invocation.measured, correct, invocation.timing.as_ref())
}

fn sample_from_timing(
    measured: &crate::platform::Measured,
    correct: bool,
    timing: Option<&Value>,
) -> SampleReport {
    let cache_hit = timing
        .and_then(|value| value.get("cache_hit"))
        .and_then(Value::as_bool);
    let phases = timing
        .and_then(|value| value.get("phases_ms"))
        .and_then(shape_phases);
    sample_report(measured, correct, cache_hit, phases)
}

fn correct_sample(
    measured: &crate::platform::Measured,
    project: &GeneratedProject,
    expectation: Expectation,
    project_root: &Path,
) -> bool {
    if measured.timed_out {
        return false;
    }
    match expectation {
        Expectation::CheckSuccess => measured.status_code == Some(0),
        Expectation::CheckE2020 => {
            measured.status_code == Some(1)
                && project
                    .expected_check_code
                    .is_some_and(|code| String::from_utf8_lossy(&measured.stdout).contains(code))
        }
        Expectation::BuildSuccess => {
            measured.status_code == Some(0) && project_root.join("dist/program").is_file()
        }
    }
}

fn sample_report(
    measured: &crate::platform::Measured,
    correct: bool,
    cache_hit: Option<bool>,
    phases: Option<PhaseReport>,
) -> SampleReport {
    SampleReport {
        wall_ms: Some(measured.elapsed.as_secs_f64() * 1000.0),
        cpu_ms: measured.cpu_ms,
        peak_rss_bytes: measured.peak_rss_bytes,
        exit_code: measured.status_code,
        output_hash: Some(blake3::hash(&measured.stdout).to_hex().to_string()),
        correct: Some(correct),
        cache_hit,
        phases,
    }
}

#[allow(clippy::too_many_arguments)]
fn finalize_case(
    id: &str,
    target: &str,
    project: &GeneratedProject,
    language: &str,
    argv: Vec<String>,
    cache_state: &str,
    scope: &str,
    samples: Vec<SampleReport>,
    mut warnings: Vec<String>,
    project_root: &Path,
    home: &Path,
) -> CaseReport {
    warnings.dedup();
    let metrics = metrics_for_case(&samples, project_root, home);
    let failed = samples.iter().any(|sample| sample.correct == Some(false));
    let status = if failed { "failed" } else { "ok" };
    let reason = if failed {
        Some("at least one sample failed its correctness oracle".to_owned())
    } else {
        None
    };
    CaseReport::from_samples(
        id,
        source_hash(project),
        language,
        target,
        Vec::new(),
        argv,
        cache_state,
        scope,
        status,
        reason,
        samples,
        metrics,
        warnings,
    )
}

fn metrics_for_case(samples: &[SampleReport], project_root: &Path, home: &Path) -> MetricsReport {
    let mut metrics = MetricsReport::from_samples(samples);
    metrics.cache_bytes = directory_size(&home.join("cache"));
    metrics.dist_bytes = directory_size(&project_root.join("dist"));
    metrics.binary_bytes = file_size(&project_root.join("dist/program"));
    metrics
}

fn read_timing_file(path: &Path) -> Option<Value> {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
}

fn shape_phases(value: &Value) -> Option<PhaseReport> {
    let get = |name: &str| value.get(name).and_then(serde_json::Value::as_f64);
    Some(PhaseReport {
        check: get("check"),
        cache_lookup: get("cache_lookup"),
        mir: get("mir"),
        codegen: get("codegen"),
        object_write: get("object_write"),
        link: get("link"),
        cache_publish: get("cache_publish"),
        total: get("total"),
    })
}

fn clear_build_state(project_root: &Path, home: &Path) -> std::io::Result<()> {
    for path in [
        project_root.join("dist"),
        project_root.join(".scatto"),
        home.join("cache"),
    ] {
        match fs::remove_dir_all(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn base_env(home: &Path, runtime: &Path) -> BTreeMap<OsString, OsString> {
    let mut envs = BTreeMap::new();
    envs.insert(
        OsString::from("PATH"),
        OsString::from("/usr/bin:/bin:/usr/sbin:/sbin"),
    );
    envs.insert(OsString::from("SCATTO_HOME"), home.as_os_str().to_owned());
    envs.insert(OsString::from("TMPDIR"), home.join("tmp").into_os_string());
    envs.insert(
        OsString::from("SCATTO_RUNTIME_ARCHIVE"),
        runtime.as_os_str().to_owned(),
    );
    envs.insert(OsString::from("TZ"), OsString::from("UTC"));
    envs.insert(OsString::from("LC_ALL"), OsString::from("C"));
    envs.insert(OsString::from("LANG"), OsString::from("C"));
    envs
}

fn base_tool_env(directory: &Path) -> BTreeMap<OsString, OsString> {
    let home = directory.join("home");
    let gocache = directory.join("gocache");
    let tmp = directory.join("tmp");
    let _ = fs::create_dir_all(&home);
    let _ = fs::create_dir_all(&gocache);
    let _ = fs::create_dir_all(&tmp);
    let mut envs = BTreeMap::new();
    envs.insert(
        OsString::from("PATH"),
        OsString::from("/usr/local/bin:/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin"),
    );
    envs.insert(OsString::from("LC_ALL"), OsString::from("C"));
    envs.insert(OsString::from("LANG"), OsString::from("C"));
    envs.insert(OsString::from("HOME"), home.into_os_string());
    envs.insert(OsString::from("GOCACHE"), gocache.into_os_string());
    envs.insert(OsString::from("TMPDIR"), tmp.into_os_string());
    envs
}

fn sample_plan(profile: Profile, id: &str) -> SamplePlan {
    let (warmups, samples, timeout) = match (profile, id) {
        (Profile::Full, "w1-100k-check") => (1, 3, Duration::from_secs(300)),
        (Profile::Full, "cmp-rust-compile" | "cmp-go-compile") => (1, 10, Duration::from_secs(120)),
        (Profile::Full, _) => (3, 20, Duration::from_secs(120)),
        (Profile::Quick, "w1-100k-check") => (1, 1, Duration::from_secs(300)),
        (Profile::Quick, "cmp-rust-compile" | "cmp-go-compile") => (1, 5, Duration::from_secs(120)),
        (Profile::Quick, _) => (1, 5, Duration::from_secs(120)),
    };
    SamplePlan {
        warmups,
        samples,
        timeout,
    }
}

fn comparison_sample_floor(profile: Profile) -> usize {
    match profile {
        Profile::Quick => 5,
        Profile::Full => 10,
    }
}

fn ensure_runtime(root: &Path) -> Result<PathBuf, String> {
    let directory = root.join("target/bench-runtime");
    fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    let archive = directory.join("libscatto_runtime.a");
    let source_dir = root.join("crates/scatto-runtime/src");
    let source = source_dir.join("lib.rs");
    let mut sources = fs::read_dir(&source_dir)
        .map_err(|error| error.to_string())?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "rs"))
        .collect::<Vec<_>>();
    if sources.is_empty() {
        return Err("runtime source directory contains no Rust files".to_owned());
    }
    sources.sort();
    let rebuild = match fs::metadata(&archive) {
        Ok(archive) => match archive.modified() {
            Ok(archive_modified) => sources.iter().any(|source| {
                fs::metadata(source)
                    .and_then(|metadata| metadata.modified())
                    .map_or(true, |source_modified| archive_modified < source_modified)
            }),
            Err(_) => true,
        },
        Err(_) => true,
    };
    if !rebuild {
        return Ok(archive);
    }
    let temporary = directory.join(format!(".libscatto_runtime.{}.a", std::process::id()));
    let _ = fs::remove_file(&temporary);
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| OsString::from("rustc"));
    let dependencies = root.join("target/debug/deps");
    let getrandom = find_getrandom_rlib(&dependencies)?;
    let output = Command::new(rustc)
        .args(["--crate-type=staticlib", "--crate-name=scatto_runtime"])
        .args(["--edition=2024", "-C", "panic=abort", "-O"])
        .arg("-L")
        .arg(format!("dependency={}", dependencies.display()))
        .arg("--extern")
        .arg(format!("getrandom={}", getrandom.display()))
        .arg(&source)
        .arg("-o")
        .arg(&temporary)
        .output()
        .map_err(|error| format!("cannot start rustc for runtime: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "runtime build failed:\n{}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    fs::rename(&temporary, &archive).map_err(|error| error.to_string())?;
    Ok(archive)
}

fn find_getrandom_rlib(dependencies: &Path) -> Result<PathBuf, String> {
    let mut matches = fs::read_dir(dependencies)
        .map_err(|error| format!("cannot read dependency directory: {error}"))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name().is_some_and(|name| {
                let name = name.to_string_lossy();
                name.starts_with("libgetrandom-") && name.ends_with(".rlib")
            })
        })
        .collect::<Vec<_>>();
    matches.sort_by_key(|path| {
        fs::metadata(path)
            .and_then(|metadata| metadata.modified())
            .ok()
    });
    matches
        .pop()
        .ok_or_else(|| format!("expected a getrandom rlib in {}", dependencies.display()))
}

fn scatto_target(scatto: &Path) -> Result<String, String> {
    let output = Command::new(scatto)
        .args(["--version", "--json"])
        .output()
        .map_err(|error| format!("cannot query Scatto target: {error}"))?;
    if !output.status.success() {
        return Err("Scatto target query failed".to_owned());
    }
    let value: Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("invalid version JSON: {error}"))?;
    value
        .get("target")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "version JSON has no target".to_owned())
}

fn unsupported_case(id: &str, reason: &str) -> CaseReport {
    CaseReport::from_samples(
        id,
        String::new(),
        "unknown",
        std::env::consts::ARCH,
        Vec::new(),
        Vec::new(),
        "other",
        "not executed",
        "unsupported",
        Some(reason.to_owned()),
        Vec::new(),
        MetricsReport {
            median_wall_ms: None,
            p95_wall_ms: None,
            toolchain_bytes: None,
            packages_bytes: None,
            cache_bytes: None,
            dist_bytes: None,
            peak_temp_bytes: None,
            binary_bytes: None,
        },
        Vec::new(),
    )
}

fn failed_case(id: &str, project: &GeneratedProject, reason: String) -> CaseReport {
    CaseReport::from_samples(
        id,
        source_hash(project),
        "scatto",
        std::env::consts::ARCH,
        Vec::new(),
        Vec::new(),
        "other",
        "failed before sampling",
        "failed",
        Some(reason),
        Vec::new(),
        MetricsReport {
            median_wall_ms: None,
            p95_wall_ms: None,
            toolchain_bytes: None,
            packages_bytes: None,
            cache_bytes: None,
            dist_bytes: None,
            peak_temp_bytes: None,
            binary_bytes: None,
        },
        Vec::new(),
    )
}

fn output_excerpt(measured: &crate::platform::Measured) -> String {
    let stderr = String::from_utf8_lossy(&measured.stderr);
    let stdout = String::from_utf8_lossy(&measured.stdout);
    let selected = if stderr.trim().is_empty() {
        stdout
    } else {
        stderr
    };
    selected.lines().take(4).collect::<Vec<_>>().join(" | ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comparison_workload_hash_is_stable_across_run_directories() {
        let root = std::env::temp_dir().join(format!(
            "scatto-bench-compare-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        for tool in [Tool::Rust, Tool::Go] {
            let first = comparison_project(&root.join("first"), tool).unwrap().0;
            let second = comparison_project(&root.join("second"), tool).unwrap().0;
            assert_eq!(source_hash(&first), source_hash(&second));
            assert_eq!(first.sources.len(), 1);
        }
        let _ = fs::remove_dir_all(root);
    }
}
