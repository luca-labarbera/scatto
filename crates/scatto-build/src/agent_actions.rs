use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Component, Path, PathBuf};

use scatto_diagnostics::{Diagnostic, DiagnosticCode, Fix, FixApplicability, Severity, Span};
use scatto_hir::{FunctionId, HirExpr, HirExprKind, HirModule, HirStmt, ValueRef};
use scatto_source::SourceHash;
use serde::Serialize;

use crate::semantic::{SEMANTIC_SCHEMA_VERSION, SemanticQueryError};
use crate::{CheckOutput, LOCK_RELATIVE_PATH, MANIFEST_RELATIVE_PATH, Project, ProjectError};

pub const MAX_ACTION_ITEMS: usize = 200;

#[derive(Debug, Clone, Serialize)]
pub struct ProposedFixReport {
    pub schema_version: u32,
    pub revision: String,
    pub dry_run: bool,
    pub source_kind: String,
    pub diagnostics: Vec<ProposedDiagnostic>,
    pub edits: Vec<ProposedEdit>,
    pub truncated: bool,
    pub analysis_complete: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProposedDiagnostic {
    pub code: String,
    pub severity: Severity,
    pub message: String,
    pub span: Option<Span>,
    pub safe_fixes: usize,
    pub review_fixes: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProposedEdit {
    pub path: String,
    pub start_byte: usize,
    pub end_byte: usize,
    pub source_hash: String,
    pub replacement: String,
    pub applicability: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct TestPlanReport {
    pub schema_version: u32,
    pub revision: String,
    pub changed: Vec<String>,
    pub tests: Vec<PlannedTest>,
    pub full_suite: bool,
    pub reasons: Vec<TestPlanReason>,
    pub truncated: bool,
    pub analysis_complete: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct PlannedTest {
    pub id: String,
    pub source_path: String,
    pub function: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct TestPlanReason {
    pub path: String,
    pub reason: String,
}

pub fn propose_fix(project: &Project) -> Result<ProposedFixReport, SemanticQueryError> {
    let checked = project.check_read_only(false)?;
    let sources = checked
        .sources()
        .iter()
        .map(|source| (source.path().to_owned(), source.text().to_owned()))
        .collect::<BTreeMap<_, _>>();
    let mut diagnostics = Vec::new();
    let mut edits = BTreeMap::<(String, usize, usize, String), ProposedEdit>::new();
    let mut truncated = false;
    for diagnostic in checked.report().diagnostics() {
        let safe = diagnostic
            .fixes
            .iter()
            .filter(|fix| fix.applicability == FixApplicability::Safe)
            .count();
        let review = diagnostic.fixes.len().saturating_sub(safe);
        diagnostics.push(ProposedDiagnostic {
            code: diagnostic.code.to_string(),
            severity: diagnostic.severity,
            message: diagnostic.message.clone(),
            span: diagnostic.primary.clone(),
            safe_fixes: safe,
            review_fixes: review,
        });
        for fix in diagnostic
            .fixes
            .iter()
            .filter(|fix| fix.applicability == FixApplicability::Safe)
        {
            for edit in safe_edits(fix, &sources) {
                let key = (
                    edit.path.clone(),
                    edit.start_byte,
                    edit.end_byte,
                    edit.replacement.clone(),
                );
                if edits.len() >= MAX_ACTION_ITEMS && !edits.contains_key(&key) {
                    truncated = true;
                    continue;
                }
                edits.insert(key, edit);
            }
        }
    }
    for diagnostic in checked.report().diagnostics() {
        if diagnostic.code != DiagnosticCode::E2013 {
            continue;
        }
        if let Some(edit) = remove_unused_import_edit(checked.analysis(), &sources, diagnostic) {
            let key = (
                edit.path.clone(),
                edit.start_byte,
                edit.end_byte,
                edit.replacement.clone(),
            );
            if edits.len() >= MAX_ACTION_ITEMS && !edits.contains_key(&key) {
                truncated = true;
            } else {
                edits.insert(key, edit);
            }
        }
    }
    let mut edits = non_overlapping(edits.into_values().collect());
    if edits.len() > MAX_ACTION_ITEMS {
        edits.truncate(MAX_ACTION_ITEMS);
        truncated = true;
    }
    if diagnostics.len() > MAX_ACTION_ITEMS {
        diagnostics.truncate(MAX_ACTION_ITEMS);
        truncated = true;
    }
    Ok(ProposedFixReport {
        schema_version: SEMANTIC_SCHEMA_VERSION,
        revision: checked.revision().to_owned(),
        dry_run: true,
        source_kind: "compiler_safe_fixes".to_owned(),
        diagnostics,
        edits,
        truncated,
        analysis_complete: checked.success(),
    })
}

fn remove_unused_import_edit(
    analysis: &scatto_hir::Analysis,
    sources: &BTreeMap<String, String>,
    diagnostic: &Diagnostic,
) -> Option<ProposedEdit> {
    let span = diagnostic.primary.as_ref()?;
    let module = analysis.module_by_source_path(span.path())?;
    let import = module.imports.iter().find(|import| {
        import.alias_span.path() == span.path()
            && import.alias_span.start_byte() == span.start_byte()
            && import.alias_span.end_byte() == span.end_byte()
    })?;
    let source = sources.get(span.path())?;
    if !diagnostic
        .message
        .contains(&format!("import `{}`", import.alias))
    {
        return None;
    }
    let start = import.span.start_byte();
    let end = import.span.end_byte();
    if end > source.len() || !source.is_char_boundary(start) || !source.is_char_boundary(end) {
        return None;
    }
    let line_start = source[..start].rfind('\n').map_or(0, |index| index + 1);
    let leading = &source[line_start..start];
    let whole_line = leading.trim().is_empty();
    let (start, end) = if whole_line {
        let mut end = end;
        if source[end..].starts_with("\r\n") {
            end += 2;
        } else if source[end..].starts_with('\n') {
            end += 1;
        }
        (line_start, end)
    } else {
        (start, end)
    };
    Some(ProposedEdit {
        path: span.path().to_owned(),
        start_byte: start,
        end_byte: end,
        source_hash: SourceHash::of(source.as_bytes()).to_hex(),
        replacement: String::new(),
        applicability: "safe".to_owned(),
    })
}

pub fn test_plan(
    project: &Project,
    changed: &[String],
) -> Result<TestPlanReport, SemanticQueryError> {
    let changed = normalize_changed(project.root(), changed)?;
    let checked = project.check_read_only(true)?;
    let mut reasons = Vec::new();
    let mut full_suite = !checked.success();
    let mut selected = BTreeSet::<(String, String, String)>::new();

    if !checked.success() {
        reasons.push(TestPlanReason {
            path: "*".to_owned(),
            reason: "checked test snapshot is incomplete; affected selection is unsafe".to_owned(),
        });
    }

    if changed.is_empty() {
        full_suite = true;
        reasons.push(TestPlanReason {
            path: "*".to_owned(),
            reason: "no changed paths were supplied".to_owned(),
        });
    }
    for path in &changed {
        if path == MANIFEST_RELATIVE_PATH || path == LOCK_RELATIVE_PATH || !path.ends_with(".sctt")
        {
            full_suite = true;
            reasons.push(TestPlanReason {
                path: path.clone(),
                reason: "manifest, lock or non-source change can affect the full graph".to_owned(),
            });
        }
    }

    let mut changed_symbols = BTreeSet::<String>::new();
    let mut changed_tests = BTreeSet::<(String, String, String)>::new();
    for path in &changed {
        if path.starts_with("tests/") {
            if let Some(module) = checked.analysis().module_by_source_path(path) {
                let before = changed_tests.len();
                for function in &module.functions {
                    if is_test_function(module, &function.name) {
                        changed_tests.insert((
                            format!("{}::{}", module.path, function.name),
                            module.source_path.clone(),
                            function.name.clone(),
                        ));
                    }
                }
                if changed_tests.len() == before {
                    full_suite = true;
                    reasons.push(TestPlanReason {
                        path: path.clone(),
                        reason:
                            "changed test module has no discoverable test in the current snapshot"
                                .to_owned(),
                    });
                }
            } else {
                full_suite = true;
                reasons.push(TestPlanReason {
                    path: path.clone(),
                    reason: "changed test path is absent from the current snapshot".to_owned(),
                });
            }
            reasons.push(TestPlanReason {
                path: path.clone(),
                reason: "changed test module".to_owned(),
            });
            continue;
        }
        if let Some(module) = checked.analysis().module_by_source_path(path) {
            changed_symbols.insert(canonical_module_id(project, module));
            for function in &module.functions {
                changed_symbols.insert(canonical_function_id(project, module, &function.name));
            }
            for declaration in &module.types {
                let kind = match declaration.kind {
                    scatto_hir::TypeDeclKind::Struct => "struct",
                    scatto_hir::TypeDeclKind::Enum => "enum",
                    scatto_hir::TypeDeclKind::Distinct => "distinct",
                    scatto_hir::TypeDeclKind::Alias => "alias",
                };
                changed_symbols.insert(format!(
                    "{}::{}::{kind}::{}",
                    project.manifest().package().name(),
                    module.path,
                    declaration.name
                ));
            }
        } else {
            full_suite = true;
            reasons.push(TestPlanReason {
                path: path.clone(),
                reason: "changed path is not present in the checked source snapshot".to_owned(),
            });
        }
    }

    if !changed_symbols.is_empty() {
        let reverse = reverse_dependencies(project, &checked);
        let mut affected = changed_symbols.clone();
        let mut pending = changed_symbols.iter().cloned().collect::<VecDeque<_>>();
        while let Some(symbol) = pending.pop_front() {
            if let Some(parents) = reverse.get(&symbol) {
                for parent in parents {
                    if affected.insert(parent.clone()) {
                        pending.push_back(parent.clone());
                    }
                }
            }
        }
        for module in &checked.analysis().modules {
            if !module.source_path.starts_with("tests/") {
                continue;
            }
            let module_id = canonical_module_id(project, module);
            let module_changed = affected.contains(&module_id);
            for function in &module.functions {
                if !is_test_function(module, &function.name) {
                    continue;
                }
                let id = format!("{}::{}", module.path, function.name);
                let canonical = canonical_function_id(project, module, &function.name);
                if module_changed || affected.contains(&id) || affected.contains(&canonical) {
                    selected.insert((id, module.source_path.clone(), function.name.clone()));
                }
            }
        }
    }
    selected.extend(changed_tests);

    if full_suite {
        for test in discover_checks(&checked) {
            selected.insert((test.id, test.source_path, test.function));
        }
    }

    let full_suite_ids = if full_suite {
        discover_checks(&checked)
            .into_iter()
            .map(|test| test.id)
            .collect::<BTreeSet<_>>()
    } else {
        BTreeSet::new()
    };
    let mut tests = selected
        .into_iter()
        .map(|(id, source_path, function)| {
            let reason = if full_suite && full_suite_ids.contains(&id) {
                "full_suite"
            } else {
                "affected"
            };
            PlannedTest {
                id,
                source_path,
                function,
                reason: reason.to_owned(),
            }
        })
        .collect::<Vec<_>>();
    tests.sort_by(|left, right| {
        left.source_path
            .cmp(&right.source_path)
            .then_with(|| left.function.cmp(&right.function))
    });
    let truncated = tests.len() > MAX_ACTION_ITEMS || reasons.len() > MAX_ACTION_ITEMS;
    tests.truncate(MAX_ACTION_ITEMS);
    reasons.truncate(MAX_ACTION_ITEMS);
    Ok(TestPlanReport {
        schema_version: SEMANTIC_SCHEMA_VERSION,
        revision: checked.revision().to_owned(),
        changed,
        tests,
        full_suite,
        reasons,
        truncated,
        analysis_complete: checked.success(),
    })
}

fn discover_checks(checked: &CheckOutput) -> Vec<PlannedTest> {
    let mut tests = Vec::new();
    for module in &checked.analysis().modules {
        for function in &module.functions {
            if is_test_function(module, &function.name) {
                tests.push(PlannedTest {
                    id: format!("{}::{}", module.path, function.name),
                    source_path: module.source_path.clone(),
                    function: function.name.clone(),
                    reason: "full_suite".to_owned(),
                });
            }
        }
    }
    tests.sort_by(|left, right| {
        left.source_path
            .cmp(&right.source_path)
            .then_with(|| left.function.cmp(&right.function))
    });
    tests
}

fn safe_edits(fix: &Fix, sources: &BTreeMap<String, String>) -> Vec<ProposedEdit> {
    fix.edits
        .iter()
        .filter_map(|edit| {
            let source = sources.get(edit.span.path())?;
            if SourceHash::of(source.as_bytes()).to_hex() != edit.source_hash {
                return None;
            }
            if edit.span.end_byte() > source.len()
                || !source.is_char_boundary(edit.span.start_byte())
                || !source.is_char_boundary(edit.span.end_byte())
            {
                return None;
            }
            Some(ProposedEdit {
                path: edit.span.path().to_owned(),
                start_byte: edit.span.start_byte(),
                end_byte: edit.span.end_byte(),
                source_hash: edit.source_hash.clone(),
                replacement: edit.replacement.clone(),
                applicability: "safe".to_owned(),
            })
        })
        .collect()
}

fn non_overlapping(mut edits: Vec<ProposedEdit>) -> Vec<ProposedEdit> {
    edits.sort_by(|left, right| {
        left.path
            .cmp(&right.path)
            .then_with(|| left.start_byte.cmp(&right.start_byte))
            .then_with(|| left.end_byte.cmp(&right.end_byte))
    });
    let mut result = Vec::new();
    let mut current_path: Option<String> = None;
    let mut current_end = 0usize;
    for edit in edits {
        if current_path.as_deref() == Some(edit.path.as_str()) && edit.start_byte < current_end {
            continue;
        }
        current_end = edit.end_byte;
        current_path = Some(edit.path.clone());
        result.push(edit);
    }
    result
}

fn normalize_changed(root: &Path, changed: &[String]) -> Result<Vec<String>, SemanticQueryError> {
    let canonical_root = root
        .canonicalize()
        .map_err(|source| project_io("resolve project root for changed paths", root, source))?;
    let mut normalized = BTreeSet::new();
    for value in changed {
        if value.trim().is_empty() {
            continue;
        }
        let path = Path::new(value);
        let relative = if path.is_absolute() {
            let stripped = path.strip_prefix(&canonical_root).map_err(|_| {
                project_io(
                    "resolve changed path",
                    path,
                    std::io::Error::other("changed path is outside the project root"),
                )
            })?;
            lexical_relative(stripped)?
        } else {
            lexical_relative(path)?
        };
        if !path.exists() {
            // A deleted path still participates in planning; lexical
            // containment above is the only available check.
        } else {
            let canonical = path
                .canonicalize()
                .map_err(|source| project_io("resolve changed path", path, source))?;
            if !canonical.starts_with(&canonical_root) {
                return Err(project_io(
                    "resolve changed path",
                    path,
                    std::io::Error::other("changed path is outside the project root"),
                ));
            }
        }
        let relative = relative
            .to_str()
            .ok_or_else(|| {
                project_io(
                    "normalize changed path",
                    path,
                    std::io::Error::other("changed path is not valid UTF-8"),
                )
            })?
            .replace('\\', "/");
        if relative.is_empty() {
            return Err(project_io(
                "normalize changed path",
                path,
                std::io::Error::other("changed path resolves to the project root"),
            ));
        }
        normalized.insert(relative);
    }
    Ok(normalized.into_iter().collect())
}

fn lexical_relative(path: &Path) -> Result<PathBuf, SemanticQueryError> {
    let mut clean = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(value) => clean.push(value),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(project_io(
                    "normalize changed path",
                    path,
                    std::io::Error::other("changed paths must remain inside the project root"),
                ));
            }
        }
    }
    Ok(clean)
}

fn project_io(operation: &'static str, path: &Path, source: std::io::Error) -> SemanticQueryError {
    SemanticQueryError::Project(ProjectError::Io {
        operation,
        path: path.to_path_buf(),
        source,
    })
}

fn is_test_function(module: &HirModule, name: &str) -> bool {
    module.source_path.starts_with("tests/")
        && name.starts_with("test_")
        && module.function(name).is_some_and(|function| {
            function.signature.parameters.is_empty()
                && function.signature.return_type == Some(scatto_hir::Type::Unit)
        })
}

fn canonical_module_id(project: &Project, module: &HirModule) -> String {
    format!("{}::{}", project.manifest().package().name(), module.path)
}

fn canonical_function_id(project: &Project, module: &HirModule, name: &str) -> String {
    format!(
        "{}::{}::fn::{}",
        project.manifest().package().name(),
        module.path,
        name
    )
}

fn reverse_dependencies(
    project: &Project,
    checked: &CheckOutput,
) -> BTreeMap<String, BTreeSet<String>> {
    let mut reverse = BTreeMap::<String, BTreeSet<String>>::new();
    let analysis = checked.analysis();
    let mut function_ids = BTreeMap::<FunctionId, String>::new();
    for module in &analysis.modules {
        for function in &module.functions {
            function_ids.insert(
                function.id,
                canonical_function_id(project, module, &function.name),
            );
        }
    }
    for module in &analysis.modules {
        let source = canonical_module_id(project, module);
        for function in &module.functions {
            let source_fn = canonical_function_id(project, module, &function.name);
            let mut calls = BTreeSet::new();
            collect_calls(&function.body, &mut calls);
            for target in calls {
                if let Some(target_id) = function_ids.get(&target) {
                    reverse
                        .entry(target_id.clone())
                        .or_default()
                        .insert(source_fn.clone());
                }
            }
        }
        for import in &module.imports {
            if let Some(target) = analysis.module_by_path(&import.path) {
                reverse
                    .entry(canonical_module_id(project, target))
                    .or_default()
                    .insert(source.clone());
            }
        }
    }
    reverse
}

fn collect_calls(block: &scatto_hir::HirBlock, calls: &mut BTreeSet<FunctionId>) {
    for statement in &block.statements {
        match statement {
            HirStmt::Using { value, .. }
            | HirStmt::Let { value, .. }
            | HirStmt::Assign { value, .. }
            | HirStmt::Expr { expr: value, .. } => collect_expression_calls(value, calls),
            HirStmt::Return { value, .. } => {
                if let Some(value) = value {
                    collect_expression_calls(value, calls);
                }
            }
            HirStmt::If {
                condition,
                then_block,
                else_branch,
                ..
            } => {
                collect_expression_calls(condition, calls);
                collect_calls(then_block, calls);
                if let Some(branch) = else_branch {
                    match branch {
                        scatto_hir::ElseBranch::Block(block) => collect_calls(block, calls),
                        scatto_hir::ElseBranch::If(_) => collect_else_if_calls(branch, calls),
                    }
                }
            }
            HirStmt::While {
                condition, body, ..
            } => {
                collect_expression_calls(condition, calls);
                collect_calls(body, calls);
            }
            HirStmt::ForEach { iterable, body, .. } => {
                collect_expression_calls(iterable, calls);
                collect_calls(body, calls);
            }
            HirStmt::Break { .. } | HirStmt::Continue { .. } | HirStmt::Invalid { .. } => {}
        }
    }
}

fn collect_else_if_calls(branch: &scatto_hir::ElseBranch, calls: &mut BTreeSet<FunctionId>) {
    if let scatto_hir::ElseBranch::If(statement) = branch {
        let block = scatto_hir::HirBlock {
            statements: vec![(**statement).clone()],
            span: statement_span(statement),
        };
        collect_calls(&block, calls);
    }
}

fn statement_span(statement: &HirStmt) -> Span {
    match statement {
        HirStmt::Using { span, .. }
        | HirStmt::Let { span, .. }
        | HirStmt::Assign { span, .. }
        | HirStmt::Return { span, .. }
        | HirStmt::If { span, .. }
        | HirStmt::While { span, .. }
        | HirStmt::ForEach { span, .. }
        | HirStmt::Break { span }
        | HirStmt::Continue { span }
        | HirStmt::Expr { span, .. }
        | HirStmt::Invalid { span } => span.clone(),
    }
}

fn collect_expression_calls(expression: &HirExpr, calls: &mut BTreeSet<FunctionId>) {
    match &expression.kind {
        HirExprKind::Path(ValueRef::Function(function)) => {
            calls.insert(*function);
        }
        HirExprKind::Path(_)
        | HirExprKind::Unit
        | HirExprKind::Bool(_)
        | HirExprKind::Int(_)
        | HirExprKind::Float(_)
        | HirExprKind::String(_)
        | HirExprKind::Hole { .. }
        | HirExprKind::Invalid => {}
        HirExprKind::Group(inner) | HirExprKind::Unary(_, inner) => {
            collect_expression_calls(inner, calls);
        }
        HirExprKind::Tuple(items) => {
            for item in items {
                collect_expression_calls(item, calls);
            }
        }
        HirExprKind::Struct { fields, .. } => {
            for field in fields {
                collect_expression_calls(&field.value, calls);
            }
        }
        HirExprKind::Field { base, .. } | HirExprKind::TupleField { base, .. } => {
            collect_expression_calls(base, calls);
        }
        HirExprKind::Call {
            target, arguments, ..
        } => {
            if let Some(scatto_hir::CallTarget::Function(function)) = target {
                calls.insert(*function);
            }
            for argument in arguments {
                collect_expression_calls(argument, calls);
            }
        }
        HirExprKind::Await(inner) | HirExprKind::Try(inner) => {
            collect_expression_calls(inner, calls);
        }
        HirExprKind::Match { scrutinee, arms } => {
            collect_expression_calls(scrutinee, calls);
            for arm in arms {
                collect_expression_calls(&arm.value, calls);
            }
        }
        HirExprKind::Binary(_, left, right) => {
            collect_expression_calls(left, calls);
            collect_expression_calls(right, calls);
        }
    }
}
