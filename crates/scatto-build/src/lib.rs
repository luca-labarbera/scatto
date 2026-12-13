//! Project discovery, checking, native build orchestration and execution.

mod adapter_manifest;
mod agent_actions;
mod c_binding;
mod documentation;
mod error;
mod format;
mod manifest;
mod packages;
mod permission;
mod process;
mod project;
mod runner;
mod runtime;
mod semantic;
mod template;

pub use adapter_manifest::{
    MAX_NATIVE_ADAPTER_ARTIFACT_BYTES, MAX_NATIVE_ADAPTER_DEPENDENCIES,
    MAX_NATIVE_ADAPTER_IO_BYTES, MAX_NATIVE_ADAPTER_MANIFEST_BYTES,
    MAX_NATIVE_ADAPTER_MANIFEST_SCHEMA, MAX_NATIVE_ADAPTER_PERMISSIONS, MAX_NATIVE_ADAPTER_SYMBOLS,
    NativeAdapterBridge, NativeAdapterDependency, NativeAdapterManifest,
    NativeAdapterManifestError, NativeAdapterManifestValidationError, NativeAdapterProcessSpec,
    NativeAdapterProtocol, NativeAdapterSymbol, NativeAdapterTarget,
    validate_native_adapter_manifest,
};
pub use agent_actions::{
    MAX_ACTION_ITEMS, PlannedTest, ProposedDiagnostic, ProposedEdit, ProposedFixReport,
    TestPlanReason, TestPlanReport, propose_fix, test_plan,
};
pub use c_binding::{
    CBindingBundleAction, CBindingBundleReport, CBindingProbeOptions, CBindingReport,
    analyze_c_binding, process_c_binding_bundle, verify_c_binding_probe,
};
pub use documentation::{
    DependencyApi, DocumentationOutput, PublicApi, PublicField, PublicFunction, PublicModule,
    PublicParameter, PublicType, PublicVariant,
};
pub use error::{BuildError, ProjectError};
pub use format::{FormatEngine, FormatOutput};
pub use manifest::{
    DEFAULT_TEST_TIMEOUT_MS, MANIFEST_FILE_NAME, MAX_TEST_TIMEOUT_MS, MIN_TEST_TIMEOUT_MS,
    Manifest, ManifestError, PackageManifest, validate_name,
};
pub use packages::{
    add_dependency, export_locked_registry, fetch_dependencies, parse_add_argument,
    pin_native_adapter, registry_root, remove_dependency, unpin_native_adapter,
    update_dependencies, validate_locked_adapter,
};
pub use permission::{PermissionError, Permissions, RunPolicy};
pub use process::{PROCESS_OUTPUT_LIMIT, ProcessError, ProcessOutcome, run_with_timeout};
pub use project::{
    ARTIFACT_RELATIVE_PATH, BuildOptions, BuildOutput, BuildProfile, BuildTimings, CheckOutput,
    LOCK_RELATIVE_PATH, MANIFEST_RELATIVE_PATH, Project, RunOutput, default_cache_root,
};
pub use runner::{TestReport, TestResult};
pub use runtime::{
    RuntimeArchiveError, resolve_compress_adapter_archive, resolve_http_server_adapter_archive,
    resolve_net_adapter_archive, resolve_runtime_archive, resolve_sqlite_adapter_archive,
};
pub use semantic::{
    ContextReport, DependencyContext, FieldDetail, FunctionSummary, ImpactReport, InspectReport,
    IssueContext, ModuleContext, PackageContext, ParameterDetail, ReferenceRecord,
    ReferencesReport, SEMANTIC_SCHEMA_VERSION, SemanticQueryError, SymbolDetail, SymbolReference,
    TypeSummary, VariantDetail, context, impact, inspect, references,
};
pub use template::{MAIN_TEMPLATE, TEST_TEMPLATE, TemplateError, create_project};

/// Check a standalone generated module in memory before publishing its source.
pub fn check_generated_module(source: &str) -> Result<(), String> {
    let analysis = scatto_hir::analyze([scatto_hir::ModuleSource::new("src/bridge.sctt", source)]);
    let result = scatto_types::check(&analysis);
    if result.program.is_some() {
        return Ok(());
    }
    Err(result.diagnostics.first().map_or_else(
        || "generated module failed type checking".to_owned(),
        |diagnostic| diagnostic.message.clone(),
    ))
}
