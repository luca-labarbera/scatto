use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::error::Error;
use std::fmt;

use scatto_diagnostics::{Diagnostic, Severity, Span};
use scatto_hir::{
    Analysis, CallTarget, Constructor, FunctionId, HirBlock, HirExpr, HirExprKind, HirFunction,
    HirModule, HirPattern, HirPatternKind, HirStmt, HirTypeDecl, NominalTypeId, Type, TypeDeclKind,
    TypeKind, ValueRef, Visibility,
};
use scatto_package::{DependencySpec, Lockfile};
use serde::Serialize;

use crate::documentation::documentation_map;
use crate::{CheckOutput, Project, ProjectError};

pub const SEMANTIC_SCHEMA_VERSION: u32 = 1;

#[derive(Debug)]
pub enum SemanticQueryError {
    Project(ProjectError),
    NotFound(String),
    Ambiguous(String),
    Invalid(String),
}

impl fmt::Display for SemanticQueryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Project(error) => write!(formatter, "{error}"),
            Self::NotFound(symbol) => write!(formatter, "semantic symbol `{symbol}` was not found"),
            Self::Ambiguous(symbol) => write!(
                formatter,
                "semantic symbol `{symbol}` is ambiguous; use the canonical symbol ID"
            ),
            Self::Invalid(message) => formatter.write_str(message),
        }
    }
}

impl Error for SemanticQueryError {}

impl From<ProjectError> for SemanticQueryError {
    fn from(error: ProjectError) -> Self {
        Self::Project(error)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ContextReport {
    pub schema_version: u32,
    pub revision: String,
    pub package: PackageContext,
    pub modules: Vec<ModuleContext>,
    pub dependencies: Vec<DependencyContext>,
    pub dependencies_complete: bool,
    pub dependency_error: Option<String>,
    pub unresolved: Vec<IssueContext>,
    pub analysis_complete: bool,
    pub truncated: bool,
    pub next_page: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PackageContext {
    pub name: String,
    pub version: String,
    pub edition: String,
    pub kind: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModuleContext {
    pub path: String,
    pub source_path: String,
    pub local: bool,
    pub functions: Vec<FunctionSummary>,
    pub types: Vec<TypeSummary>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FunctionSummary {
    pub id: String,
    pub name: String,
    pub visibility: String,
    pub signature: String,
    pub is_async: bool,
    pub effects: Vec<String>,
    pub contains_resource: bool,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize)]
pub struct TypeSummary {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub visibility: String,
    pub signature: String,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize)]
pub struct DependencyContext {
    pub alias: String,
    pub package: String,
    pub requirement: String,
    pub resolved_version: Option<String>,
    pub archive_sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct IssueContext {
    pub code: String,
    pub severity: Severity,
    pub message: String,
    pub span: Option<Span>,
}

#[derive(Debug, Clone, Serialize)]
pub struct InspectReport {
    pub schema_version: u32,
    pub revision: String,
    pub symbol: SymbolDetail,
    pub direct_references: Vec<ReferenceRecord>,
    pub analysis_complete: bool,
    pub truncated: bool,
    pub next_page: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReferencesReport {
    pub schema_version: u32,
    pub revision: String,
    pub symbol: String,
    pub references: Vec<ReferenceRecord>,
    pub truncated: bool,
    pub next_page: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ImpactReport {
    pub schema_version: u32,
    pub revision: String,
    pub symbol: String,
    pub direct: Vec<SymbolReference>,
    pub transitive: Vec<SymbolReference>,
    pub confidence: String,
    pub truncated: bool,
    pub next_page: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SymbolDetail {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub module: String,
    pub source_path: String,
    pub local: bool,
    pub visibility: String,
    pub span: Span,
    pub signature: String,
    pub docs: Option<String>,
    pub is_async: Option<bool>,
    pub effects: Vec<String>,
    pub actual_effects: Vec<String>,
    pub contains_resource: bool,
    pub parameters: Vec<ParameterDetail>,
    pub fields: Vec<FieldDetail>,
    pub variants: Vec<VariantDetail>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ParameterDetail {
    pub name: String,
    pub ty: String,
    pub contains_resource: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct FieldDetail {
    pub name: String,
    pub ty: String,
    pub visibility: String,
    pub docs: Option<String>,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize)]
pub struct VariantDetail {
    pub name: String,
    pub payload: Vec<String>,
    pub docs: Option<String>,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReferenceRecord {
    pub kind: String,
    pub source_symbol: String,
    pub span: Span,
    pub confidence: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SymbolReference {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub module: String,
    pub span: Span,
}

struct SymbolEntry {
    detail: SymbolDetail,
}

struct SemanticIndex {
    local_paths: BTreeSet<String>,
    package_name: String,
    symbols: BTreeMap<String, SymbolEntry>,
    function_ids: BTreeMap<FunctionId, String>,
    type_ids: BTreeMap<NominalTypeId, String>,
    modules: Vec<ModuleContext>,
    references: Vec<(String, ReferenceRecord)>,
}

pub fn context(project: &Project) -> Result<ContextReport, SemanticQueryError> {
    let checked = project.check_read_only(false)?;
    let index = SemanticIndex::build(project, &checked);
    let package = project.manifest().package();
    let (dependencies, dependencies_complete, dependency_error) =
        dependency_context(project, project.manifest().dependencies());
    Ok(ContextReport {
        schema_version: SEMANTIC_SCHEMA_VERSION,
        revision: checked.revision().to_owned(),
        package: PackageContext {
            name: package.name().to_owned(),
            version: package.version().to_owned(),
            edition: package.edition().to_owned(),
            kind: package.kind().to_owned(),
        },
        modules: index.modules,
        dependencies,
        dependencies_complete,
        dependency_error,
        unresolved: checked.report().diagnostics().iter().map(issue).collect(),
        analysis_complete: checked.success(),
        truncated: false,
        next_page: None,
    })
}

pub fn inspect(project: &Project, query: &str) -> Result<InspectReport, SemanticQueryError> {
    let checked = project.check_read_only(false)?;
    let index = SemanticIndex::build(project, &checked);
    let id = index.resolve(query)?;
    let entry = index
        .symbols
        .get(id)
        .ok_or_else(|| SemanticQueryError::NotFound(id.to_owned()))?;
    Ok(InspectReport {
        schema_version: SEMANTIC_SCHEMA_VERSION,
        revision: checked.revision().to_owned(),
        symbol: entry.detail.clone(),
        direct_references: index.references_for(id),
        analysis_complete: checked.success(),
        truncated: false,
        next_page: None,
    })
}

pub fn references(project: &Project, query: &str) -> Result<ReferencesReport, SemanticQueryError> {
    let checked = project.check_read_only(false)?;
    let index = SemanticIndex::build(project, &checked);
    let id = index.resolve(query)?;
    Ok(ReferencesReport {
        schema_version: SEMANTIC_SCHEMA_VERSION,
        revision: checked.revision().to_owned(),
        symbol: id.to_owned(),
        references: index.references_for(id),
        truncated: false,
        next_page: None,
    })
}

pub fn impact(project: &Project, query: &str) -> Result<ImpactReport, SemanticQueryError> {
    let checked = project.check_read_only(false)?;
    let index = SemanticIndex::build(project, &checked);
    let id = index.resolve(query)?;
    let reverse = index.reverse_graph();
    let direct_ids = reverse.get(id).cloned().unwrap_or_default();
    let mut transitive_ids = BTreeSet::new();
    let mut pending = direct_ids.iter().cloned().collect::<VecDeque<_>>();
    while let Some(current) = pending.pop_front() {
        if current == id || !transitive_ids.insert(current.clone()) {
            continue;
        }
        if let Some(parents) = reverse.get(&current) {
            pending.extend(parents.iter().cloned());
        }
    }
    Ok(ImpactReport {
        schema_version: SEMANTIC_SCHEMA_VERSION,
        revision: checked.revision().to_owned(),
        symbol: id.to_owned(),
        direct: direct_ids
            .iter()
            .filter_map(|symbol| index.symbol_reference(symbol))
            .collect(),
        transitive: transitive_ids
            .iter()
            .filter_map(|symbol| index.symbol_reference(symbol))
            .collect(),
        confidence: "definite".to_owned(),
        truncated: false,
        next_page: None,
    })
}

impl SemanticIndex {
    fn build(project: &Project, checked: &CheckOutput) -> Self {
        let local_paths = checked
            .local_paths()
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>();
        let source_text = checked
            .sources()
            .iter()
            .map(|source| (source.path().to_owned(), source.text()))
            .collect::<BTreeMap<_, _>>();
        let docs = source_text
            .iter()
            .map(|(path, text)| (path.clone(), documentation_map(text)))
            .collect::<BTreeMap<_, _>>();
        let package_name = project.manifest().package().name().to_owned();
        let actual_effects = checked
            .checked()
            .map(|program| {
                program
                    .modules
                    .iter()
                    .flat_map(|module| &module.functions)
                    .map(|function| {
                        (
                            function.id,
                            function
                                .actual_effects
                                .iter()
                                .map(|effect| effect.name().to_owned())
                                .collect::<Vec<_>>(),
                        )
                    })
                    .collect::<BTreeMap<_, _>>()
            })
            .unwrap_or_default();
        let mut index = Self {
            local_paths,
            package_name,
            symbols: BTreeMap::new(),
            function_ids: BTreeMap::new(),
            type_ids: BTreeMap::new(),
            modules: Vec::new(),
            references: Vec::new(),
        };

        for module in &checked.analysis().modules {
            index.insert_module(
                checked.analysis(),
                module,
                docs.get(&module.source_path),
                &actual_effects,
            );
        }
        index.collect_references(checked.analysis());
        index.modules.sort_by(|left, right| {
            left.path
                .cmp(&right.path)
                .then_with(|| left.source_path.cmp(&right.source_path))
        });
        index
    }

    fn insert_module(
        &mut self,
        analysis: &Analysis,
        module: &HirModule,
        docs: Option<&BTreeMap<usize, String>>,
        actual_effects: &BTreeMap<FunctionId, Vec<String>>,
    ) {
        let local = self.local_paths.contains(&module.source_path);
        let package = self.module_package(module, local);
        let mut functions = Vec::new();
        let mut types = Vec::new();
        for declaration in &module.types {
            let id = symbol_id(
                &package,
                module,
                type_kind(declaration.kind),
                &declaration.name,
            );
            let signature = type_signature(analysis, declaration);
            let detail = SymbolDetail {
                id: id.clone(),
                kind: type_kind(declaration.kind).to_owned(),
                name: declaration.name.clone(),
                module: module.path.to_string(),
                source_path: module.source_path.clone(),
                local,
                visibility: visibility(declaration.visibility).to_owned(),
                span: declaration.span.clone(),
                signature: signature.clone(),
                docs: documentation_at(docs, declaration.span.start_byte()),
                is_async: None,
                effects: Vec::new(),
                actual_effects: Vec::new(),
                contains_resource: declaration
                    .fields
                    .iter()
                    .any(|field| analysis.types.contains_resource(field.ty))
                    || declaration
                        .variants
                        .iter()
                        .flat_map(|variant| &variant.payload)
                        .any(|ty| analysis.types.contains_resource(*ty)),
                parameters: Vec::new(),
                fields: declaration
                    .fields
                    .iter()
                    .map(|field| FieldDetail {
                        name: field.name.clone(),
                        ty: analysis.types.name(field.ty),
                        visibility: visibility(field.visibility).to_owned(),
                        docs: documentation_at(docs, field.name_span.start_byte()),
                        span: field.span.clone(),
                    })
                    .collect(),
                variants: declaration
                    .variants
                    .iter()
                    .map(|variant| VariantDetail {
                        name: variant.name.clone(),
                        payload: variant
                            .payload
                            .iter()
                            .map(|ty| analysis.types.name(*ty))
                            .collect(),
                        docs: documentation_at(docs, variant.name_span.start_byte()),
                        span: variant.span.clone(),
                    })
                    .collect(),
            };
            self.type_ids.insert(declaration.id, id.clone());
            self.symbols.insert(id.clone(), SymbolEntry { detail });
            types.push(TypeSummary {
                id,
                name: declaration.name.clone(),
                kind: type_kind(declaration.kind).to_owned(),
                visibility: visibility(declaration.visibility).to_owned(),
                signature,
                span: declaration.span.clone(),
            });
        }

        for function in &module.functions {
            let id = symbol_id(&package, module, "fn", &function.name);
            let signature = function_signature(analysis, function);
            let effects = function
                .signature
                .effects
                .iter()
                .map(|effect| effect.name().to_owned())
                .collect::<Vec<_>>();
            let actual_effects = actual_effects
                .get(&function.id)
                .cloned()
                .unwrap_or_default();
            let contains_resource = function
                .signature
                .parameters
                .iter()
                .filter_map(|parameter| parameter.ty)
                .any(|ty| analysis.types.contains_resource(ty))
                || function
                    .signature
                    .return_type
                    .is_some_and(|ty| analysis.types.contains_resource(ty));
            let detail = SymbolDetail {
                id: id.clone(),
                kind: "function".to_owned(),
                name: function.name.clone(),
                module: module.path.to_string(),
                source_path: module.source_path.clone(),
                local,
                visibility: visibility(function.visibility).to_owned(),
                span: function.span.clone(),
                signature: signature.clone(),
                docs: documentation_at(docs, function.span.start_byte()),
                is_async: Some(function.signature.is_async),
                effects: effects.clone(),
                actual_effects,
                contains_resource,
                parameters: function
                    .signature
                    .parameters
                    .iter()
                    .map(|parameter| ParameterDetail {
                        name: parameter.name.clone(),
                        ty: parameter
                            .ty
                            .map(|ty| analysis.types.name(ty))
                            .unwrap_or_else(|| "<unresolved>".to_owned()),
                        contains_resource: parameter
                            .ty
                            .is_some_and(|ty| analysis.types.contains_resource(ty)),
                    })
                    .collect(),
                fields: Vec::new(),
                variants: Vec::new(),
            };
            self.function_ids.insert(function.id, id.clone());
            self.symbols.insert(id.clone(), SymbolEntry { detail });
            functions.push(FunctionSummary {
                id,
                name: function.name.clone(),
                visibility: visibility(function.visibility).to_owned(),
                signature,
                is_async: function.signature.is_async,
                effects,
                contains_resource,
                span: function.span.clone(),
            });
        }
        self.modules.push(ModuleContext {
            path: module.path.to_string(),
            source_path: module.source_path.clone(),
            local,
            functions,
            types,
        });
    }

    fn module_package(&self, module: &HirModule, local: bool) -> String {
        if local {
            self.package_name.clone()
        } else {
            module
                .path
                .segments()
                .first()
                .cloned()
                .unwrap_or_else(|| self.package_name.clone())
        }
    }

    fn collect_references(&mut self, analysis: &Analysis) {
        let mut records = Vec::new();
        for module in &analysis.modules {
            let package =
                self.module_package(module, self.local_paths.contains(&module.source_path));
            for declaration in &module.types {
                let source_id = symbol_id(
                    &package,
                    module,
                    type_kind(declaration.kind),
                    &declaration.name,
                );
                for field in &declaration.fields {
                    self.push_type_reference(
                        analysis,
                        field.ty,
                        &field.span,
                        &source_id,
                        "type",
                        &mut records,
                    );
                }
                for variant in &declaration.variants {
                    for ty in &variant.payload {
                        self.push_type_reference(
                            analysis,
                            *ty,
                            &variant.span,
                            &source_id,
                            "type",
                            &mut records,
                        );
                    }
                }
            }
            for function in &module.functions {
                let source_id = symbol_id(&package, module, "fn", &function.name);
                for parameter in &function.signature.parameters {
                    if let Some(ty) = parameter.ty {
                        self.push_type_reference(
                            analysis,
                            ty,
                            &parameter.span,
                            &source_id,
                            "type",
                            &mut records,
                        );
                    }
                }
                if let Some(ty) = function.signature.return_type {
                    self.push_type_reference(
                        analysis,
                        ty,
                        &function.span,
                        &source_id,
                        "type",
                        &mut records,
                    );
                }
                for local in &function.locals {
                    if let Some(ty) = local.ty {
                        self.push_type_reference(
                            analysis,
                            ty,
                            &local.span,
                            &source_id,
                            "type",
                            &mut records,
                        );
                    }
                }
                self.walk_block(analysis, &function.body, &source_id, &mut records);
            }
        }
        records.sort_by(|left, right| {
            left.1
                .span
                .path()
                .cmp(right.1.span.path())
                .then_with(|| left.1.span.start_byte().cmp(&right.1.span.start_byte()))
                .then_with(|| left.0.cmp(&right.0))
                .then_with(|| left.1.kind.cmp(&right.1.kind))
        });
        self.references = records;
    }

    fn walk_block(
        &self,
        analysis: &Analysis,
        block: &HirBlock,
        source: &str,
        records: &mut Vec<(String, ReferenceRecord)>,
    ) {
        for statement in &block.statements {
            self.walk_statement(analysis, statement, source, records);
        }
    }

    fn walk_statement(
        &self,
        analysis: &Analysis,
        statement: &HirStmt,
        source: &str,
        records: &mut Vec<(String, ReferenceRecord)>,
    ) {
        match statement {
            HirStmt::Using { value, .. } | HirStmt::Expr { expr: value, .. } => {
                self.walk_expression(analysis, value, source, records);
            }
            HirStmt::Let {
                annotation, value, ..
            } => {
                if let Some(ty) = annotation {
                    self.push_type_reference(analysis, *ty, &value.span, source, "type", records);
                }
                self.walk_expression(analysis, value, source, records);
            }
            HirStmt::Assign {
                target,
                target_span,
                value,
                ..
            } => {
                if let ValueRef::Function(function) = target {
                    self.push_symbol_reference(*function, "read", target_span, source, records);
                }
                self.walk_expression(analysis, value, source, records);
            }
            HirStmt::Return { value, .. } => {
                if let Some(value) = value {
                    self.walk_expression(analysis, value, source, records);
                }
            }
            HirStmt::If {
                condition,
                then_block,
                else_branch,
                ..
            } => {
                self.walk_expression(analysis, condition, source, records);
                self.walk_block(analysis, then_block, source, records);
                if let Some(branch) = else_branch {
                    match branch {
                        scatto_hir::ElseBranch::Block(block) => {
                            self.walk_block(analysis, block, source, records);
                        }
                        scatto_hir::ElseBranch::If(statement) => {
                            self.walk_statement(analysis, statement, source, records);
                        }
                    }
                }
            }
            HirStmt::While {
                condition, body, ..
            } => {
                self.walk_expression(analysis, condition, source, records);
                self.walk_block(analysis, body, source, records);
            }
            HirStmt::ForEach { iterable, body, .. } => {
                self.walk_expression(analysis, iterable, source, records);
                self.walk_block(analysis, body, source, records);
            }
            HirStmt::Break { .. } | HirStmt::Continue { .. } | HirStmt::Invalid { .. } => {}
        }
    }

    fn walk_expression(
        &self,
        analysis: &Analysis,
        expression: &HirExpr,
        source: &str,
        records: &mut Vec<(String, ReferenceRecord)>,
    ) {
        match &expression.kind {
            HirExprKind::Path(ValueRef::Function(function)) => {
                self.push_symbol_reference(*function, "read", &expression.span, source, records);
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
                self.walk_expression(analysis, inner, source, records);
            }
            HirExprKind::Tuple(items) => {
                for item in items {
                    self.walk_expression(analysis, item, source, records);
                }
            }
            HirExprKind::Struct {
                declaration,
                fields,
            } => {
                if let Some(declaration) = declaration {
                    self.push_type_id_reference(
                        *declaration,
                        &expression.span,
                        source,
                        "type",
                        records,
                    );
                }
                for field in fields {
                    self.walk_expression(analysis, &field.value, source, records);
                }
            }
            HirExprKind::Field { base, .. } | HirExprKind::TupleField { base, .. } => {
                self.walk_expression(analysis, base, source, records);
            }
            HirExprKind::Call {
                target,
                type_arguments,
                arguments,
            } => {
                if let Some(target) = target {
                    match target {
                        CallTarget::Function(function) => {
                            self.push_symbol_reference(
                                *function,
                                "call",
                                &expression.span,
                                source,
                                records,
                            );
                        }
                        CallTarget::Constructor(constructor) => {
                            self.push_constructor_reference(
                                *constructor,
                                &expression.span,
                                source,
                                records,
                            );
                        }
                        CallTarget::DistinctConstructor(declaration) => {
                            self.push_type_id_reference(
                                *declaration,
                                &expression.span,
                                source,
                                "type",
                                records,
                            );
                        }
                        CallTarget::RefinedTryFrom(declaration) => {
                            self.push_type_id_reference(
                                *declaration,
                                &expression.span,
                                source,
                                "type",
                                records,
                            );
                        }
                        CallTarget::Builtin(_) => {}
                    }
                }
                for ty in type_arguments {
                    self.push_type_reference(
                        analysis,
                        *ty,
                        &expression.span,
                        source,
                        "type",
                        records,
                    );
                }
                for argument in arguments {
                    self.walk_expression(analysis, argument, source, records);
                }
            }
            HirExprKind::Await(inner) | HirExprKind::Try(inner) => {
                self.walk_expression(analysis, inner, source, records);
            }
            HirExprKind::Match { scrutinee, arms } => {
                self.walk_expression(analysis, scrutinee, source, records);
                for arm in arms {
                    self.walk_pattern(&arm.pattern, source, records);
                    self.walk_expression(analysis, &arm.value, source, records);
                }
            }
            HirExprKind::Binary(_, left, right) => {
                self.walk_expression(analysis, left, source, records);
                self.walk_expression(analysis, right, source, records);
            }
        }
    }

    fn walk_pattern(
        &self,
        pattern: &HirPattern,
        source: &str,
        records: &mut Vec<(String, ReferenceRecord)>,
    ) {
        match &pattern.kind {
            HirPatternKind::Tuple(items) => {
                for item in items {
                    self.walk_pattern(item, source, records);
                }
            }
            HirPatternKind::Constructor { target, payload } => {
                if let Some(target) = target {
                    self.push_constructor_reference(*target, &pattern.span, source, records);
                }
                for item in payload {
                    self.walk_pattern(item, source, records);
                }
            }
            HirPatternKind::Wildcard
            | HirPatternKind::Binding { .. }
            | HirPatternKind::Bool(_)
            | HirPatternKind::Int(_) => {}
        }
    }

    fn push_constructor_reference(
        &self,
        constructor: Constructor,
        span: &Span,
        source: &str,
        records: &mut Vec<(String, ReferenceRecord)>,
    ) {
        if let Constructor::Nominal { declaration, .. } = constructor {
            self.push_type_id_reference(declaration, span, source, "type", records);
        }
    }

    fn push_symbol_reference(
        &self,
        function: FunctionId,
        kind: &str,
        span: &Span,
        source: &str,
        records: &mut Vec<(String, ReferenceRecord)>,
    ) {
        if let Some(target) = self.function_ids.get(&function) {
            records.push((
                target.clone(),
                ReferenceRecord {
                    kind: kind.to_owned(),
                    source_symbol: source.to_owned(),
                    span: span.clone(),
                    confidence: "definite".to_owned(),
                },
            ));
        }
    }

    fn push_type_id_reference(
        &self,
        declaration: NominalTypeId,
        span: &Span,
        source: &str,
        kind: &str,
        records: &mut Vec<(String, ReferenceRecord)>,
    ) {
        if let Some(target) = self.type_ids.get(&declaration) {
            records.push((
                target.clone(),
                ReferenceRecord {
                    kind: kind.to_owned(),
                    source_symbol: source.to_owned(),
                    span: span.clone(),
                    confidence: "definite".to_owned(),
                },
            ));
        }
    }

    fn push_type_reference(
        &self,
        analysis: &Analysis,
        ty: Type,
        span: &Span,
        source: &str,
        kind: &str,
        records: &mut Vec<(String, ReferenceRecord)>,
    ) {
        match analysis.types.kind(ty) {
            TypeKind::Nominal { declaration, .. } => {
                self.push_type_id_reference(*declaration, span, source, kind, records);
            }
            TypeKind::Task(inner) | TypeKind::Array(inner) | TypeKind::Option(inner) => {
                self.push_type_reference(analysis, *inner, span, source, kind, records);
            }
            TypeKind::Map(key, value) | TypeKind::Result(key, value) => {
                self.push_type_reference(analysis, *key, span, source, kind, records);
                self.push_type_reference(analysis, *value, span, source, kind, records);
            }
            TypeKind::Tuple(items) => {
                for item in items {
                    self.push_type_reference(analysis, *item, span, source, kind, records);
                }
            }
            _ => {}
        }
    }

    fn resolve(&self, query: &str) -> Result<&str, SemanticQueryError> {
        if let Some((id, _)) = self.symbols.get_key_value(query) {
            return Ok(id);
        }
        let Some((module, name)) = query.rsplit_once('.') else {
            return Err(SemanticQueryError::NotFound(query.to_owned()));
        };
        let mut matches = self
            .symbols
            .iter()
            .filter(|(_, entry)| {
                entry.detail.module == module
                    && entry.detail.name == name
                    && matches!(entry.detail.kind.as_str(), "function" | "struct" | "enum")
            })
            .map(|(id, _)| id.as_str())
            .collect::<Vec<_>>();
        matches.sort_unstable();
        match matches.as_slice() {
            [] => Err(SemanticQueryError::NotFound(query.to_owned())),
            [id] => Ok(id),
            _ => Err(SemanticQueryError::Ambiguous(query.to_owned())),
        }
    }

    fn references_for(&self, id: &str) -> Vec<ReferenceRecord> {
        self.references
            .iter()
            .filter(|(target, _)| target == id)
            .map(|(_, record)| record.clone())
            .collect()
    }

    fn reverse_graph(&self) -> BTreeMap<String, BTreeSet<String>> {
        let mut graph = BTreeMap::<String, BTreeSet<String>>::new();
        for (target, record) in &self.references {
            if target != &record.source_symbol {
                graph
                    .entry(target.clone())
                    .or_default()
                    .insert(record.source_symbol.clone());
            }
        }
        graph
    }

    fn symbol_reference(&self, id: &str) -> Option<SymbolReference> {
        let entry = self.symbols.get(id)?;
        Some(SymbolReference {
            id: id.to_owned(),
            kind: entry.detail.kind.clone(),
            name: entry.detail.name.clone(),
            module: entry.detail.module.clone(),
            span: entry.detail.span.clone(),
        })
    }
}

fn dependency_context(
    project: &Project,
    dependencies: &[DependencySpec],
) -> (Vec<DependencyContext>, bool, Option<String>) {
    if dependencies.is_empty() {
        return (Vec::new(), true, None);
    }
    let lock = match Lockfile::load(project.root()) {
        Ok(lock) => lock,
        Err(error) => {
            return (
                dependencies
                    .iter()
                    .map(|dependency| DependencyContext {
                        alias: dependency.alias().to_owned(),
                        package: dependency.package().to_string(),
                        requirement: dependency.requirement().canonical(),
                        resolved_version: None,
                        archive_sha256: None,
                    })
                    .collect(),
                false,
                Some(error.to_string()),
            );
        }
    };
    let mut complete = true;
    let entries = dependencies
        .iter()
        .map(|dependency| {
            let locked = lock.package(dependency.package());
            complete &= locked.is_some();
            DependencyContext {
                alias: dependency.alias().to_owned(),
                package: dependency.package().to_string(),
                requirement: dependency.requirement().canonical(),
                resolved_version: locked.map(|package| package.version().to_string()),
                archive_sha256: locked.map(|package| package.archive_sha256().to_owned()),
            }
        })
        .collect();
    (entries, complete, None)
}

fn issue(diagnostic: &Diagnostic) -> IssueContext {
    IssueContext {
        code: diagnostic.code.to_string(),
        severity: diagnostic.severity,
        message: diagnostic.message.clone(),
        span: diagnostic.primary.clone(),
    }
}

fn documentation_at(docs: Option<&BTreeMap<usize, String>>, offset: usize) -> Option<String> {
    docs.and_then(|docs| docs.get(&offset).cloned())
}

fn symbol_id(package: &str, module: &HirModule, kind: &str, name: &str) -> String {
    format!("{package}::{}::{kind}::{name}", module.path)
}

fn type_kind(kind: TypeDeclKind) -> &'static str {
    match kind {
        TypeDeclKind::Struct => "struct",
        TypeDeclKind::Enum => "enum",
        TypeDeclKind::Distinct => "distinct",
        TypeDeclKind::Alias => "alias",
    }
}

fn visibility(visibility: Visibility) -> &'static str {
    match visibility {
        Visibility::Public => "public",
        Visibility::Private => "private",
    }
}

fn type_signature(analysis: &Analysis, declaration: &HirTypeDecl) -> String {
    let mut signature = if declaration.kind == TypeDeclKind::Distinct {
        format!(
            "type {} = distinct {}",
            declaration.name,
            declaration
                .underlying_type
                .map(|ty| analysis.types.name(ty))
                .unwrap_or_else(|| "<unresolved>".to_owned())
        )
    } else if declaration.kind == TypeDeclKind::Alias {
        format!(
            "type {} = {}",
            declaration.name,
            declaration
                .underlying_type
                .map(|ty| analysis.types.name(ty))
                .unwrap_or_else(|| "<unresolved>".to_owned())
        )
    } else {
        format!("{} {}", type_kind(declaration.kind), declaration.name)
    };
    if !declaration.type_parameters.is_empty() {
        signature.push('<');
        signature.push_str(
            &declaration
                .type_parameters
                .iter()
                .map(|parameter| parameter.name.as_str())
                .collect::<Vec<_>>()
                .join(", "),
        );
        signature.push('>');
    }
    if declaration.kind == TypeDeclKind::Struct {
        signature.push_str(" { ");
        signature.push_str(
            &declaration
                .fields
                .iter()
                .map(|field| format!("{}: {}", field.name, analysis.types.name(field.ty)))
                .collect::<Vec<_>>()
                .join(", "),
        );
        signature.push_str(" }");
    }
    signature
}

fn function_signature(analysis: &Analysis, function: &HirFunction) -> String {
    let mut signature = String::new();
    if function.signature.is_async {
        signature.push_str("async ");
    }
    signature.push_str("fn ");
    signature.push_str(&function.name);
    if !function.signature.type_parameters.is_empty() {
        signature.push('<');
        signature.push_str(
            &function
                .signature
                .type_parameters
                .iter()
                .map(|parameter| parameter.name.as_str())
                .collect::<Vec<_>>()
                .join(", "),
        );
        signature.push('>');
    }
    signature.push('(');
    signature.push_str(
        &function
            .signature
            .parameters
            .iter()
            .map(|parameter| {
                format!(
                    "{}: {}",
                    parameter.name,
                    parameter
                        .ty
                        .map(|ty| analysis.types.name(ty))
                        .unwrap_or_else(|| "<unresolved>".to_owned())
                )
            })
            .collect::<Vec<_>>()
            .join(", "),
    );
    signature.push_str(") -> ");
    signature.push_str(
        &function
            .signature
            .return_type
            .map(|ty| analysis.types.name(ty))
            .unwrap_or_else(|| "<unresolved>".to_owned()),
    );
    if !function.signature.effects.is_empty() {
        signature.push_str(" effects [");
        signature.push_str(
            &function
                .signature
                .effects
                .iter()
                .map(|effect| effect.name())
                .collect::<Vec<_>>()
                .join(", "),
        );
        signature.push(']');
    }
    signature
}
