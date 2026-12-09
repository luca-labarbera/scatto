//! Manifest permission requests and restricted-execution policy.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;
use std::io;
use std::path::{Component, Path};
use std::process::Command;

use scatto_diagnostics::{Diagnostic, DiagnosticCode, Span};
use scatto_effects::{Capability, Effect};
use scatto_hir::{BuiltinFunction, BuiltinModule, CallTarget, FunctionId};
use scatto_types::{
    CheckedBlock, CheckedExpr, CheckedExprKind, CheckedFunction, CheckedProgram, CheckedStmt,
    ElseBranch,
};

use crate::{BuildError, Manifest};

const MAX_PERMISSION_ENTRIES: usize = 64;
const MAX_PERMISSION_VALUE_BYTES: usize = 4_096;
const MAX_ENV_NAME_BYTES: usize = 128;

/// Capability request lists parsed from the optional `[permissions]` table.
///
/// An empty list requests nothing. Values are canonicalized and retained for
/// the later resource-level adapters; M3.3 policy checks capability classes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Permissions {
    entries: BTreeMap<Capability, Vec<String>>,
    args: bool,
}

impl Permissions {
    #[cfg(test)]
    pub(crate) fn from_entries(
        entries: impl IntoIterator<Item = (Capability, Vec<String>)>,
    ) -> Result<Self, PermissionError> {
        Self::from_entries_and_args(entries, false)
    }

    pub(crate) fn from_entries_and_args(
        entries: impl IntoIterator<Item = (Capability, Vec<String>)>,
        args: bool,
    ) -> Result<Self, PermissionError> {
        let mut canonical = BTreeMap::new();
        for (capability, mut values) in entries {
            if values.len() > MAX_PERMISSION_ENTRIES {
                return Err(PermissionError {
                    capability,
                    entry: None,
                    reason: "too many permission entries",
                });
            }
            for (entry, value) in values.iter().enumerate() {
                validate_permission_value(capability, entry, value)?;
            }
            values.sort_unstable();
            values.dedup();
            if !values.is_empty() {
                canonical.insert(capability, values);
            }
        }
        Ok(Self {
            entries: canonical,
            args,
        })
    }

    /// Returns true when a resource value or the process-argument request is
    /// present for the capability.
    pub fn requested(&self, capability: Capability) -> bool {
        (capability == Capability::Env && self.args)
            || self
                .entries
                .get(&capability)
                .is_some_and(|values| !values.is_empty())
    }

    /// Whether `[permissions] args = true` was explicitly requested.
    pub fn requested_args(&self) -> bool {
        self.args
    }

    /// Canonical resource values for adapter-level checks in a later ticket.
    pub fn values(&self, capability: Capability) -> &[String] {
        self.entries
            .get(&capability)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }
}

/// Operator grants for one restricted run.
///
/// A manifest request never grants itself. The effective class-level grant is
/// the intersection of non-empty manifest requests and these operator tokens.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunPolicy {
    grants: BTreeSet<Capability>,
}

impl RunPolicy {
    /// Explicit restricted mode with no external capability grants.
    pub fn restricted() -> Self {
        Self::default()
    }

    /// Add one explicit operator grant.
    pub fn grant(&mut self, capability: Capability) {
        self.grants.insert(capability);
    }

    /// Whether the operator granted this capability class.
    pub fn grants(&self, capability: Capability) -> bool {
        self.grants.contains(&capability)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionError {
    capability: Capability,
    entry: Option<usize>,
    reason: &'static str,
}

impl fmt::Display for PermissionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "permissions.{}", self.capability.name())?;
        if let Some(entry) = self.entry {
            write!(formatter, " entry {}", entry + 1)?;
        }
        write!(formatter, " is invalid: {}", self.reason)
    }
}

impl Error for PermissionError {}

pub(crate) fn entry_policy_diagnostics(
    program: &CheckedProgram,
    manifest: &Manifest,
    policy: &RunPolicy,
) -> Vec<Diagnostic> {
    let Some(module) = program.module_by_source_path(crate::project::ENTRY_SOURCE_PATH) else {
        return Vec::new();
    };
    let Some(function) = module.function(crate::project::ENTRY_FUNCTION_NAME) else {
        return Vec::new();
    };
    function_policy_diagnostics(program, function, manifest, policy)
}

pub(crate) fn function_policy_diagnostics(
    program: &CheckedProgram,
    function: &CheckedFunction,
    manifest: &Manifest,
    policy: &RunPolicy,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    if function_reaches_env_args(program, function.id) && !manifest.permissions().requested_args() {
        diagnostics.push(policy_error(
            &function.name_span,
            format!(
                "function `{}` calls `env.args()` but the manifest does not request process arguments",
                function.name
            ),
            "[permissions] args = true".to_owned(),
            "manifest request is missing",
        ));
    }
    let uses_http_client =
        function_reaches_builtin_module(program, function.id, BuiltinModule::StdHttp);
    let uses_http_server =
        function_reaches_builtin_module(program, function.id, BuiltinModule::StdHttpServer);
    let uses_sqlite =
        function_reaches_builtin_module(program, function.id, BuiltinModule::StdSqlite);
    for effect in &function.actual_effects {
        if matches!(effect, Effect::Network) && uses_http_server {
            let capability = Capability::NetworkListen;
            if !manifest.permissions().requested(capability) {
                diagnostics.push(policy_error(
                    &function.name_span,
                    format!(
                        "function `{}` uses std.http_server but the manifest does not request `network_listen`",
                        function.name
                    ),
                    "[permissions] network_listen with at least one 127.0.0.1:PORT value".to_owned(),
                    "manifest request is missing",
                ));
            } else if !policy.grants(capability) {
                diagnostics.push(policy_error(
                    &function.name_span,
                    format!(
                        "function `{}` uses std.http_server but the operator did not grant `network_listen`",
                        function.name
                    ),
                    "scatto run --allow network_listen".to_owned(),
                    "operator grant is missing",
                ));
            }
            if !uses_http_client {
                continue;
            }
        }
        if let Some(capability) = effect.capability() {
            if !manifest.permissions().requested(capability) {
                diagnostics.push(policy_error(
                    &function.name_span,
                    format!(
                        "function `{}` requires `{}` but the manifest does not request `{}`",
                        function.name,
                        effect.name(),
                        capability.name()
                    ),
                    format!(
                        "[permissions] {} with at least one authorized value",
                        capability.name()
                    ),
                    "manifest request is missing",
                ));
                continue;
            }
            if !policy.grants(capability) {
                diagnostics.push(policy_error(
                    &function.name_span,
                    format!(
                        "function `{}` requires `{}` but the operator did not grant `{}`",
                        function.name,
                        effect.name(),
                        capability.name()
                    ),
                    format!("scatto run --allow {}", capability.name()),
                    "operator grant is missing",
                ));
            }
            continue;
        }

        if *effect == Effect::Database && uses_sqlite {
            // SQLite's concrete FileRead/FileWrite effects are checked above;
            // it receives no generic database grant that could authorize other adapters.
            continue;
        }
        if matches!(effect, Effect::Database | Effect::Native) {
            diagnostics.push(policy_error(
                &function.name_span,
                format!(
                    "function `{}` reaches `{}` but no approved restricted adapter exists",
                    function.name,
                    effect.name()
                ),
                format!(
                    "an audited adapter declaring the concrete capabilities for `{}`",
                    effect.name()
                ),
                "adapter is unavailable",
            ));
        }
    }
    diagnostics
}

fn function_reaches_builtin_module(
    program: &CheckedProgram,
    root: FunctionId,
    module: BuiltinModule,
) -> bool {
    let mut pending = vec![root];
    let mut seen = BTreeSet::new();
    while let Some(function) = pending.pop() {
        if !seen.insert(function) {
            continue;
        }
        let Some(function) = program.function(function) else {
            continue;
        };
        let mut callees = Vec::new();
        if scan_block_for_module(&function.body, module, &mut callees) {
            return true;
        }
        pending.extend(callees);
    }
    false
}

fn scan_block_for_module(
    block: &CheckedBlock,
    module: BuiltinModule,
    callees: &mut Vec<FunctionId>,
) -> bool {
    block
        .statements
        .iter()
        .any(|statement| scan_statement_for_module(statement, module, callees))
}

fn scan_statement_for_module(
    statement: &CheckedStmt,
    module: BuiltinModule,
    callees: &mut Vec<FunctionId>,
) -> bool {
    match statement {
        CheckedStmt::Using { value, .. }
        | CheckedStmt::Let { value, .. }
        | CheckedStmt::Assign { value, .. }
        | CheckedStmt::Return {
            value: Some(value), ..
        }
        | CheckedStmt::Expr { expr: value, .. } => {
            scan_expression_for_module(value, module, callees)
        }
        CheckedStmt::Return { value: None, .. }
        | CheckedStmt::Break { .. }
        | CheckedStmt::Continue { .. } => false,
        CheckedStmt::If {
            condition,
            then_block,
            else_branch,
            ..
        } => {
            scan_expression_for_module(condition, module, callees)
                || scan_block_for_module(then_block, module, callees)
                || else_branch.as_ref().is_some_and(|branch| match branch {
                    ElseBranch::Block(block) => scan_block_for_module(block, module, callees),
                    ElseBranch::If(statement) => {
                        scan_statement_for_module(statement, module, callees)
                    }
                })
        }
        CheckedStmt::While {
            condition, body, ..
        } => {
            scan_expression_for_module(condition, module, callees)
                || scan_block_for_module(body, module, callees)
        }
        CheckedStmt::ForEach { iterable, body, .. } => {
            scan_expression_for_module(iterable, module, callees)
                || scan_block_for_module(body, module, callees)
        }
    }
}

fn scan_expression_for_module(
    expression: &CheckedExpr,
    module: BuiltinModule,
    callees: &mut Vec<FunctionId>,
) -> bool {
    match &expression.kind {
        CheckedExprKind::Call { target, arguments } => {
            if let CallTarget::Function(function) = target {
                callees.push(*function);
            }
            matches!(
                target,
                CallTarget::Builtin(function) if function.module() == module
                    && (module != BuiltinModule::StdHttp || function.effects().contains(&Effect::Network))
            ) || arguments
                .iter()
                .any(|argument| scan_expression_for_module(argument, module, callees))
        }
        CheckedExprKind::TaskIntrinsic {
            intrinsic,
            arguments,
        } => {
            (intrinsic.module() == module
                && (module != BuiltinModule::StdHttp
                    || intrinsic.effects().contains(&Effect::Network)))
                || arguments
                    .iter()
                    .any(|argument| scan_expression_for_module(argument, module, callees))
        }
        CheckedExprKind::TimeSleep { delay } => {
            module == BuiltinModule::StdTime || scan_expression_for_module(delay, module, callees)
        }
        CheckedExprKind::Group(inner)
        | CheckedExprKind::Await(inner)
        | CheckedExprKind::Try(inner)
        | CheckedExprKind::Field { base: inner, .. }
        | CheckedExprKind::TupleField { base: inner, .. }
        | CheckedExprKind::DistinctValue { base: inner }
        | CheckedExprKind::Unary(_, inner) => scan_expression_for_module(inner, module, callees),
        CheckedExprKind::Tuple(elements) => elements
            .iter()
            .any(|element| scan_expression_for_module(element, module, callees)),
        CheckedExprKind::Struct { fields, .. } => fields
            .iter()
            .any(|field| scan_expression_for_module(&field.value, module, callees)),
        CheckedExprKind::Constructor { arguments, .. } => arguments
            .iter()
            .any(|argument| scan_expression_for_module(argument, module, callees)),
        CheckedExprKind::ServerRun { server, handler } => {
            callees.push(*handler);
            module == BuiltinModule::StdHttpServer
                || scan_expression_for_module(server, module, callees)
        }
        CheckedExprKind::Match { scrutinee, arms } => {
            scan_expression_for_module(scrutinee, module, callees)
                || arms
                    .iter()
                    .any(|arm| scan_expression_for_module(&arm.value, module, callees))
        }
        CheckedExprKind::Binary(_, left, right) => {
            scan_expression_for_module(left, module, callees)
                || scan_expression_for_module(right, module, callees)
        }
        _ => false,
    }
}

fn function_reaches_env_args(program: &CheckedProgram, root: FunctionId) -> bool {
    let mut pending = vec![root];
    let mut seen = BTreeSet::new();
    while let Some(function) = pending.pop() {
        if !seen.insert(function) {
            continue;
        }
        let Some(function) = program.function(function) else {
            continue;
        };
        let mut callees = Vec::new();
        if scan_block(&function.body, &mut callees) {
            return true;
        }
        pending.extend(callees);
    }
    false
}

fn scan_block(block: &CheckedBlock, callees: &mut Vec<FunctionId>) -> bool {
    block
        .statements
        .iter()
        .any(|statement| scan_statement(statement, callees))
}

fn scan_statement(statement: &CheckedStmt, callees: &mut Vec<FunctionId>) -> bool {
    match statement {
        CheckedStmt::Using { value, .. }
        | CheckedStmt::Let { value, .. }
        | CheckedStmt::Assign { value, .. }
        | CheckedStmt::Return {
            value: Some(value), ..
        }
        | CheckedStmt::Expr { expr: value, .. } => scan_expression(value, callees),
        CheckedStmt::Return { value: None, .. }
        | CheckedStmt::Break { .. }
        | CheckedStmt::Continue { .. } => false,
        CheckedStmt::If {
            condition,
            then_block,
            else_branch,
            ..
        } => {
            scan_expression(condition, callees)
                || scan_block(then_block, callees)
                || else_branch
                    .as_ref()
                    .is_some_and(|branch| scan_else(branch, callees))
        }
        CheckedStmt::While {
            condition, body, ..
        } => scan_expression(condition, callees) || scan_block(body, callees),
        CheckedStmt::ForEach { iterable, body, .. } => {
            scan_expression(iterable, callees) || scan_block(body, callees)
        }
    }
}

fn scan_else(branch: &ElseBranch, callees: &mut Vec<FunctionId>) -> bool {
    match branch {
        ElseBranch::Block(block) => scan_block(block, callees),
        ElseBranch::If(statement) => scan_statement(statement, callees),
    }
}

fn scan_expression(expression: &CheckedExpr, callees: &mut Vec<FunctionId>) -> bool {
    match &expression.kind {
        CheckedExprKind::Call { target, arguments } => {
            if let CallTarget::Function(function) = target {
                callees.push(*function);
            }
            matches!(target, CallTarget::Builtin(BuiltinFunction::EnvArgs))
                || arguments
                    .iter()
                    .any(|argument| scan_expression(argument, callees))
        }
        CheckedExprKind::Group(inner)
        | CheckedExprKind::Field { base: inner, .. }
        | CheckedExprKind::DistinctValue { base: inner }
        | CheckedExprKind::TupleField { base: inner, .. }
        | CheckedExprKind::Await(inner)
        | CheckedExprKind::TimeSleep { delay: inner }
        | CheckedExprKind::Try(inner)
        | CheckedExprKind::Unary(_, inner) => scan_expression(inner, callees),
        CheckedExprKind::Tuple(elements) => elements
            .iter()
            .any(|element| scan_expression(element, callees)),
        CheckedExprKind::Struct { fields, .. } => fields
            .iter()
            .any(|field| scan_expression(&field.value, callees)),
        CheckedExprKind::Constructor { arguments, .. } => arguments
            .iter()
            .any(|argument| scan_expression(argument, callees)),
        CheckedExprKind::TaskIntrinsic { arguments, .. } => arguments
            .iter()
            .any(|argument| scan_expression(argument, callees)),
        CheckedExprKind::ServerRun { server, handler } => {
            callees.push(*handler);
            scan_expression(server, callees)
        }
        CheckedExprKind::Match { scrutinee, arms } => {
            scan_expression(scrutinee, callees)
                || arms.iter().any(|arm| scan_expression(&arm.value, callees))
        }
        CheckedExprKind::Binary(_, left, right) => {
            scan_expression(left, callees) || scan_expression(right, callees)
        }
        CheckedExprKind::Unit
        | CheckedExprKind::Bool(_)
        | CheckedExprKind::Int(_)
        | CheckedExprKind::Float(_)
        | CheckedExprKind::String(_)
        | CheckedExprKind::Local(_) => false,
    }
}

pub(crate) fn restricted_execution_command(
    executable: &Path,
    root: &Path,
    manifest: &Manifest,
    policy: &RunPolicy,
) -> Result<Command, BuildError> {
    let mut command = Command::new(executable);
    command.current_dir(root).env_clear();
    // This variable controls the runtime's documented GC stress test hook. It
    // is not a user secret and is the only ambient runtime setting forwarded.
    if let Some(value) = std::env::var_os("SCATTO_GC_STRESS") {
        command.env("SCATTO_GC_STRESS", value);
    }
    if policy.grants(Capability::FileRead) && manifest.permissions().requested(Capability::FileRead)
    {
        let roots = manifest.permissions().values(Capability::FileRead);
        if roots.len() > scatto_abi::MAX_FS_READ_ROOTS {
            return Err(BuildError::Io {
                operation: "apply filesystem_read permission roots",
                path: root.to_path_buf(),
                source: io::Error::other("filesystem_read root count exceeds the runtime limit"),
            });
        }
        for (index, value) in roots.iter().enumerate() {
            let candidate = root.join(value);
            let canonical = candidate.canonicalize().map_err(|source| BuildError::Io {
                operation: "canonicalize filesystem_read permission root",
                path: candidate,
                source,
            })?;
            command.env(
                format!("{}{index}", scatto_abi::FS_READ_ROOT_ENV_PREFIX),
                canonical.as_os_str(),
            );
        }
        command.env(scatto_abi::FS_READ_ROOT_COUNT_ENV, roots.len().to_string());
    }
    if policy.grants(Capability::FileWrite)
        && manifest.permissions().requested(Capability::FileWrite)
    {
        let roots = manifest.permissions().values(Capability::FileWrite);
        if roots.len() > scatto_abi::MAX_FS_WRITE_ROOTS {
            return Err(BuildError::Io {
                operation: "apply filesystem_write permission roots",
                path: root.to_path_buf(),
                source: io::Error::other("filesystem_write root count exceeds the runtime limit"),
            });
        }
        for (index, value) in roots.iter().enumerate() {
            let candidate = root.join(value);
            let canonical = candidate.canonicalize().map_err(|source| BuildError::Io {
                operation: "canonicalize filesystem_write permission root",
                path: candidate,
                source,
            })?;
            if !canonical.is_dir() {
                return Err(BuildError::Io {
                    operation: "validate filesystem_write permission root",
                    path: canonical,
                    source: io::Error::other(
                        "filesystem_write permission roots must be directories",
                    ),
                });
            }
            command.env(
                format!("{}{index}", scatto_abi::FS_WRITE_ROOT_ENV_PREFIX),
                canonical.as_os_str(),
            );
        }
        command.env(scatto_abi::FS_WRITE_ROOT_COUNT_ENV, roots.len().to_string());
    }
    if policy.grants(Capability::Env) && manifest.permissions().requested(Capability::Env) {
        let names = manifest.permissions().values(Capability::Env);
        if names.len() > scatto_abi::MAX_ENV_ACCESS_ENTRIES {
            return Err(BuildError::Io {
                operation: "apply env permission allowlist",
                path: root.to_path_buf(),
                source: io::Error::other("env permission entry count exceeds the runtime limit"),
            });
        }
        for (index, name) in names.iter().enumerate() {
            command.env(
                format!("{}{index}", scatto_abi::ENV_ACCESS_NAME_ENV_PREFIX),
                name,
            );
            if let Some(value) = std::env::var_os(name) {
                let value = value.to_str().ok_or_else(|| BuildError::Io {
                    operation: "validate env permission value",
                    path: root.to_path_buf(),
                    source: io::Error::other("authorized environment value must be valid UTF-8"),
                })?;
                command.env(
                    format!("{}{index}", scatto_abi::ENV_ACCESS_VALUE_ENV_PREFIX),
                    value,
                );
            }
        }
        command.env(scatto_abi::ENV_ACCESS_COUNT_ENV, names.len().to_string());
        if manifest.permissions().requested_args() {
            command.env(scatto_abi::ENV_ARGS_ALLOWED_ENV, "1");
        }
    }
    if policy.grants(Capability::NetworkListen)
        && manifest.permissions().requested(Capability::NetworkListen)
    {
        let endpoints = manifest.permissions().values(Capability::NetworkListen);
        if endpoints.len() > scatto_abi::http_server::HTTP_SERVER_MAX_ENDPOINTS {
            return Err(BuildError::Io {
                operation: "apply network_listen permission endpoints",
                path: root.to_path_buf(),
                source: io::Error::other("network_listen endpoint count exceeds the runtime limit"),
            });
        }
        for (index, endpoint) in endpoints.iter().enumerate() {
            command.env(
                format!(
                    "{}{index}",
                    scatto_abi::http_server::NETWORK_LISTEN_ENDPOINT_ENV_PREFIX
                ),
                endpoint,
            );
        }
        command.env(
            scatto_abi::http_server::NETWORK_LISTEN_COUNT_ENV,
            endpoints.len().to_string(),
        );
    }
    if policy.grants(Capability::Process) && manifest.permissions().requested(Capability::Process) {
        let allowlist =
            process_allowlist(root, manifest.permissions().values(Capability::Process))?;
        command.env(scatto_abi::process_bridge::PROCESS_ALLOWLIST_ENV, allowlist);
    }
    Ok(command)
}

fn process_allowlist(root: &Path, paths: &[String]) -> Result<String, BuildError> {
    use std::io::Read;

    use scatto_abi::process_bridge::{MAX_PROCESS_EXECUTABLE_BYTES, MAX_PROCESS_POLICY_BYTES};

    use crate::adapter_manifest::{NativeAdapterTarget, sha256_bytes, validate_native_executable};

    let invalid = |path: &Path, reason: String| BuildError::Io {
        operation: "authorize process bridge executable",
        path: path.to_path_buf(),
        source: io::Error::other(reason),
    };
    let target = crate::packages::native_adapter_host_target()
        .and_then(NativeAdapterTarget::parse)
        .ok_or_else(|| {
            invalid(
                root,
                "this host has no process bridge executable profile".to_owned(),
            )
        })?;
    let root = root
        .canonicalize()
        .map_err(|error| invalid(root, error.to_string()))?;
    let mut allowlist = BTreeMap::new();
    for relative in paths {
        let path = root.join(relative);
        let resolved = path
            .canonicalize()
            .map_err(|error| invalid(&path, error.to_string()))?;
        if resolved != path || !resolved.starts_with(&root) {
            return Err(invalid(
                &path,
                "use a regular project executable without symlinks".to_owned(),
            ));
        }
        let file = crate::project::open_pinned_source(&path)
            .map_err(|error| invalid(&path, error.to_string()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let metadata = file
                .metadata()
                .map_err(|error| invalid(&path, error.to_string()))?;
            if metadata.permissions().mode() & 0o111 == 0 {
                return Err(invalid(
                    &path,
                    "the project worker must be executable".to_owned(),
                ));
            }
        }
        let mut bytes = Vec::new();
        file.take(MAX_PROCESS_EXECUTABLE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| invalid(&path, error.to_string()))?;
        if bytes.len() as u64 > MAX_PROCESS_EXECUTABLE_BYTES {
            return Err(invalid(
                &path,
                "the process worker exceeds 256 MiB".to_owned(),
            ));
        }
        validate_native_executable(&path, &bytes, target)
            .map_err(|error| invalid(&path, error.to_string()))?;
        allowlist.insert(relative, sha256_bytes(&bytes));
    }
    let encoded =
        serde_json::to_string(&allowlist).map_err(|error| invalid(&root, error.to_string()))?;
    if encoded.len() > MAX_PROCESS_POLICY_BYTES {
        return Err(invalid(
            &root,
            "the process allowlist exceeds 32 KiB".to_owned(),
        ));
    }
    Ok(encoded)
}

fn policy_error(
    span: &Span,
    message: String,
    expected: String,
    actual: &'static str,
) -> Diagnostic {
    let mut diagnostic = Diagnostic::error(DiagnosticCode::E3002, message, Some(span.clone()));
    diagnostic.expected = Some(expected);
    diagnostic.actual = Some(actual.to_owned());
    diagnostic
}

fn validate_permission_value(
    capability: Capability,
    entry: usize,
    value: &str,
) -> Result<(), PermissionError> {
    if value.is_empty() {
        return Err(invalid(capability, entry, "value must not be empty"));
    }
    if value.len() > MAX_PERMISSION_VALUE_BYTES {
        return Err(invalid(
            capability,
            entry,
            "value exceeds the permission string limit",
        ));
    }
    if value.chars().any(char::is_control) {
        return Err(invalid(
            capability,
            entry,
            "value must not contain control characters",
        ));
    }

    match capability {
        Capability::Network => {
            validate_network_endpoint(capability, entry, value)?;
        }
        Capability::NetworkListen => {
            if scatto_abi::http_server::parse_loopback_endpoint(value).is_none() {
                return Err(invalid(
                    capability,
                    entry,
                    "expected canonical 127.0.0.1:PORT with port in 1024..=65535",
                ));
            }
        }
        Capability::FileRead | Capability::FileWrite => {
            validate_manifest_path(capability, entry, value)?;
        }
        Capability::Env => {
            if value.len() > MAX_ENV_NAME_BYTES
                || !value
                    .bytes()
                    .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
                || value.as_bytes()[0].is_ascii_digit()
            {
                return Err(invalid(
                    capability,
                    entry,
                    "expected an uppercase environment name using A-Z, 0-9 or `_`",
                ));
            }
            if value.starts_with("SCATTO_") {
                return Err(invalid(
                    capability,
                    entry,
                    "the `SCATTO_` prefix is reserved for internal runtime policy",
                ));
            }
        }
        Capability::Process => validate_manifest_path(capability, entry, value)?,
    }
    Ok(())
}

fn validate_manifest_path(
    capability: Capability,
    entry: usize,
    value: &str,
) -> Result<(), PermissionError> {
    if value.contains('\\') {
        return Err(invalid(capability, entry, "path must use `/` separators"));
    }
    let path = Path::new(value);
    let mut has_normal = false;
    for component in path.components() {
        match component {
            Component::Normal(_) => has_normal = true,
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(invalid(
                    capability,
                    entry,
                    "path must remain relative and must not contain `..`",
                ));
            }
        }
    }
    if !has_normal {
        return Err(invalid(
            capability,
            entry,
            "path must name a file or directory below the project",
        ));
    }
    Ok(())
}

fn validate_network_endpoint(
    capability: Capability,
    entry: usize,
    value: &str,
) -> Result<(), PermissionError> {
    if value.contains('#') {
        return Err(invalid(
            capability,
            entry,
            "endpoint must not contain a fragment",
        ));
    }
    let Some(remainder) = value
        .strip_prefix("https://")
        .or_else(|| value.strip_prefix("http://"))
    else {
        return Err(invalid(
            capability,
            entry,
            "expected an absolute http:// or https:// endpoint",
        ));
    };
    if value.chars().any(char::is_whitespace) {
        return Err(invalid(
            capability,
            entry,
            "endpoint must not contain whitespace",
        ));
    }
    let authority = remainder.split(['/', '?']).next().unwrap_or_default();
    if authority.is_empty()
        || authority.contains('@')
        || authority.contains('\\')
        || !authority.is_ascii()
    {
        return Err(invalid(
            capability,
            entry,
            "endpoint authority must be an ASCII host with an optional port and no credentials",
        ));
    }

    let port = if authority.starts_with('[') {
        let Some(close) = authority.find(']') else {
            return Err(invalid(
                capability,
                entry,
                "unterminated IPv6 endpoint authority",
            ));
        };
        let suffix = &authority[close + 1..];
        if suffix.is_empty() {
            None
        } else {
            Some(suffix.strip_prefix(':').ok_or_else(|| {
                invalid(
                    capability,
                    entry,
                    "expected `:port` after the IPv6 endpoint authority",
                )
            })?)
        }
    } else if let Some((host, port)) = authority.rsplit_once(':') {
        if host.is_empty() || host.contains(':') {
            return Err(invalid(
                capability,
                entry,
                "IPv6 endpoint authorities must use brackets",
            ));
        }
        Some(port)
    } else {
        None
    };

    if let Some(port) = port {
        let parsed = port.parse::<u16>().map_err(|_| {
            invalid(
                capability,
                entry,
                "endpoint port must be an integer in 1..=65535",
            )
        })?;
        if parsed == 0 {
            return Err(invalid(
                capability,
                entry,
                "endpoint port must be an integer in 1..=65535",
            ));
        }
    }
    Ok(())
}

fn invalid(capability: Capability, entry: usize, reason: &'static str) -> PermissionError {
    PermissionError {
        capability,
        entry: Some(entry),
        reason,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(values: Vec<(Capability, Vec<String>)>) -> Permissions {
        Permissions::from_entries(values).unwrap()
    }

    #[test]
    fn canonicalization_preserves_nonempty_requests() {
        let permissions = entries(vec![(
            Capability::Network,
            vec![
                "https://b.example".to_owned(),
                "https://a.example".to_owned(),
                "https://a.example".to_owned(),
            ],
        )]);

        assert!(permissions.requested(Capability::Network));
        assert_eq!(
            permissions.values(Capability::Network),
            ["https://a.example", "https://b.example"]
        );
        assert!(!permissions.requested(Capability::Env));
    }

    #[test]
    fn empty_lists_request_nothing() {
        let permissions = entries(vec![(Capability::Process, Vec::new())]);

        assert!(!permissions.requested(Capability::Process));
        assert!(permissions.values(Capability::Process).is_empty());
    }

    #[test]
    fn arguments_request_is_env_scoped_but_separate_from_names() {
        let permissions =
            Permissions::from_entries_and_args([(Capability::Env, Vec::new())], true).unwrap();

        assert!(permissions.requested(Capability::Env));
        assert!(permissions.requested_args());
        assert!(permissions.values(Capability::Env).is_empty());
    }

    #[test]
    fn malformed_resource_values_are_rejected() {
        let cases = [
            (Capability::Network, "api.example.com"),
            (Capability::Network, "https://?query"),
            (Capability::Network, "https://user:secret@example.com"),
            (Capability::Network, "https://example.com:0"),
            (Capability::Network, "https://example.com/a b"),
            (Capability::NetworkListen, "0.0.0.0:8080"),
            (Capability::NetworkListen, "127.0.0.1:80"),
            (Capability::NetworkListen, "127.0.0.1:08080"),
            (Capability::NetworkListen, "127.0.0.1:8080/path"),
            (Capability::FileRead, "../secret"),
            (Capability::FileRead, "data\\secret"),
            (Capability::FileWrite, "/tmp/out"),
            (Capability::Env, "app_mode"),
            (Capability::Process, "./ok\0bad"),
        ];

        for (capability, value) in cases {
            assert!(
                Permissions::from_entries(vec![(capability, vec![value.to_owned()])]).is_err(),
                "{capability:?} accepted {value:?}"
            );
        }
    }

    #[test]
    fn permission_errors_do_not_echo_resource_values() {
        let error = Permissions::from_entries(vec![(
            Capability::Network,
            vec!["https://user:secret@example.com".to_owned()],
        )])
        .unwrap_err();

        let message = error.to_string();
        assert!(message.contains("permissions.network entry 1"));
        assert!(!message.contains("secret"));
    }

    #[test]
    fn restricted_command_installs_canonical_read_roots_only_with_request_and_grant() {
        let root = std::env::temp_dir().join(format!(
            "scatto-permission-roots-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("data.txt"), b"data").unwrap();
        let manifest = Manifest::parse_text(
            "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[permissions]\nfilesystem_read = [\"./data.txt\"]\n",
            &root.join("scatto.toml"),
        )
        .unwrap();
        let canonical = root.join("data.txt").canonicalize().unwrap();

        let mut granted = RunPolicy::restricted();
        granted.grant(Capability::FileRead);
        let command =
            restricted_execution_command(Path::new("/bin/true"), &root, &manifest, &granted)
                .unwrap();
        assert!(command.get_envs().any(|(name, value)| {
            name == std::ffi::OsStr::new(scatto_abi::FS_READ_ROOT_COUNT_ENV)
                && value == Some(std::ffi::OsStr::new("1"))
        }));
        assert!(command.get_envs().any(|(name, value)| {
            name == std::ffi::OsStr::new("SCATTO_FS_READ_ROOT_0")
                && value == Some(canonical.as_os_str())
        }));

        let command = restricted_execution_command(
            Path::new("/bin/true"),
            &root,
            &manifest,
            &RunPolicy::restricted(),
        )
        .unwrap();
        assert!(
            !command.get_envs().any(|(name, _)| {
                name == std::ffi::OsStr::new(scatto_abi::FS_READ_ROOT_COUNT_ENV)
            })
        );

        let no_request = Manifest::parse_text(
            "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n",
            &root.join("scatto.toml"),
        )
        .unwrap();
        let command =
            restricted_execution_command(Path::new("/bin/true"), &root, &no_request, &granted)
                .unwrap();
        assert!(
            !command.get_envs().any(|(name, _)| {
                name == std::ffi::OsStr::new(scatto_abi::FS_READ_ROOT_COUNT_ENV)
            })
        );

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn restricted_command_installs_only_requested_and_granted_environment_names() {
        let root = std::env::temp_dir().join(format!(
            "scatto-permission-env-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let manifest = Manifest::parse_text(
            "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[permissions]\nenv = [\"PATH\", \"MISSING_TEST_ENV\"]\n",
            &root.join("scatto.toml"),
        )
        .unwrap();

        let mut granted = RunPolicy::restricted();
        granted.grant(Capability::Env);
        let command =
            restricted_execution_command(Path::new("/bin/true"), &root, &manifest, &granted)
                .unwrap();
        assert!(command.get_envs().any(|(name, value)| {
            name == std::ffi::OsStr::new(scatto_abi::ENV_ACCESS_COUNT_ENV)
                && value == Some(std::ffi::OsStr::new("2"))
        }));
        assert!(command.get_envs().any(|(name, value)| {
            name == std::ffi::OsStr::new("SCATTO_ENV_ACCESS_NAME_0")
                && value == Some(std::ffi::OsStr::new("MISSING_TEST_ENV"))
        }));
        assert!(command.get_envs().any(|(name, value)| {
            name == std::ffi::OsStr::new("SCATTO_ENV_ACCESS_NAME_1")
                && value == Some(std::ffi::OsStr::new("PATH"))
        }));
        assert!(
            !command
                .get_envs()
                .any(|(name, _)| { name == std::ffi::OsStr::new("SCATTO_ENV_ACCESS_VALUE_0") })
        );
        assert!(
            command
                .get_envs()
                .any(|(name, _)| { name == std::ffi::OsStr::new("SCATTO_ENV_ACCESS_VALUE_1") })
        );

        let denied = restricted_execution_command(
            Path::new("/bin/true"),
            &root,
            &manifest,
            &RunPolicy::restricted(),
        )
        .unwrap();
        assert!(!denied.get_envs().any(|(name, _)| {
            name.to_string_lossy()
                .starts_with(scatto_abi::ENV_ACCESS_NAME_ENV_PREFIX)
                || name == std::ffi::OsStr::new(scatto_abi::ENV_ACCESS_COUNT_ENV)
        }));
    }

    #[test]
    fn restricted_command_installs_arguments_marker_only_with_request_and_grant() {
        let root = std::env::temp_dir().join(format!(
            "scatto-permission-args-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let manifest = Manifest::parse_text(
            "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[permissions]\nargs = true\n",
            &root.join("scatto.toml"),
        )
        .unwrap();

        let mut granted = RunPolicy::restricted();
        granted.grant(Capability::Env);
        let command =
            restricted_execution_command(Path::new("/bin/true"), &root, &manifest, &granted)
                .unwrap();
        assert!(command.get_envs().any(|(name, value)| {
            name == std::ffi::OsStr::new(scatto_abi::ENV_ARGS_ALLOWED_ENV)
                && value == Some(std::ffi::OsStr::new("1"))
        }));
        assert!(command.get_envs().any(|(name, value)| {
            name == std::ffi::OsStr::new(scatto_abi::ENV_ACCESS_COUNT_ENV)
                && value == Some(std::ffi::OsStr::new("0"))
        }));

        let denied = restricted_execution_command(
            Path::new("/bin/true"),
            &root,
            &manifest,
            &RunPolicy::restricted(),
        )
        .unwrap();
        assert!(
            !denied.get_envs().any(|(name, _)| {
                name == std::ffi::OsStr::new(scatto_abi::ENV_ARGS_ALLOWED_ENV)
            })
        );

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn restricted_command_installs_directory_write_roots_only_with_request_and_grant() {
        let root = std::env::temp_dir().join(format!(
            "scatto-permission-write-roots-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(root.join("output")).unwrap();
        let manifest = Manifest::parse_text(
            "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[permissions]\nfilesystem_write = [\"./output\"]\n",
            &root.join("scatto.toml"),
        )
        .unwrap();
        let canonical = root.join("output").canonicalize().unwrap();

        let mut granted = RunPolicy::restricted();
        granted.grant(Capability::FileWrite);
        let command =
            restricted_execution_command(Path::new("/bin/true"), &root, &manifest, &granted)
                .unwrap();
        assert!(command.get_envs().any(|(name, value)| {
            name == std::ffi::OsStr::new(scatto_abi::FS_WRITE_ROOT_COUNT_ENV)
                && value == Some(std::ffi::OsStr::new("1"))
        }));
        assert!(command.get_envs().any(|(name, value)| {
            name == std::ffi::OsStr::new("SCATTO_FS_WRITE_ROOT_0")
                && value == Some(canonical.as_os_str())
        }));

        let command = restricted_execution_command(
            Path::new("/bin/true"),
            &root,
            &manifest,
            &RunPolicy::restricted(),
        )
        .unwrap();
        assert!(!command.get_envs().any(|(name, _)| {
            name == std::ffi::OsStr::new(scatto_abi::FS_WRITE_ROOT_COUNT_ENV)
        }));

        let file = root.join("not-a-directory");
        std::fs::write(&file, b"x").unwrap();
        let file_manifest = Manifest::parse_text(
            "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[permissions]\nfilesystem_write = [\"./not-a-directory\"]\n",
            &root.join("scatto.toml"),
        )
        .unwrap();
        assert!(
            restricted_execution_command(Path::new("/bin/true"), &root, &file_manifest, &granted)
                .is_err()
        );

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn restricted_command_installs_network_listen_policy_only_with_request_and_grant() {
        let root = std::env::temp_dir().join(format!(
            "scatto-permission-listen-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let manifest = Manifest::parse_text(
            "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[permissions]\nnetwork = [\"https://example.com\"]\nnetwork_listen = [\"127.0.0.1:8080\"]\n",
            &root.join("scatto.toml"),
        )
        .unwrap();

        let mut granted = RunPolicy::restricted();
        granted.grant(Capability::NetworkListen);
        let command =
            restricted_execution_command(Path::new("/bin/true"), &root, &manifest, &granted)
                .unwrap();
        assert!(command.get_envs().any(|(name, value)| {
            name == std::ffi::OsStr::new(scatto_abi::http_server::NETWORK_LISTEN_COUNT_ENV)
                && value == Some(std::ffi::OsStr::new("1"))
        }));
        assert!(command.get_envs().any(|(name, value)| {
            name == std::ffi::OsStr::new("SCATTO_NETWORK_LISTEN_ENDPOINT_0")
                && value == Some(std::ffi::OsStr::new("127.0.0.1:8080"))
        }));
        let denied = restricted_execution_command(
            Path::new("/bin/true"),
            &root,
            &manifest,
            &RunPolicy::restricted(),
        )
        .unwrap();
        assert!(!denied.get_envs().any(|(name, _)| {
            name == std::ffi::OsStr::new(scatto_abi::http_server::NETWORK_LISTEN_COUNT_ENV)
                || name
                    .to_string_lossy()
                    .starts_with(scatto_abi::http_server::NETWORK_LISTEN_ENDPOINT_ENV_PREFIX)
        }));

        std::fs::remove_dir_all(root).unwrap();
    }
}
