use std::collections::{BTreeMap, BTreeSet, VecDeque};

use scatto_diagnostics::{Diagnostic, DiagnosticCode, RelatedDiagnostic, Severity, Span};
use scatto_hir::{
    Analysis, BinaryOp, BuiltinFunction, BuiltinModule, CallTarget, Constructor, Effect,
    FunctionId, FunctionSignature, HirBlock, HirExpr, HirExprKind, HirFunction, HirMatchArm,
    HirPattern, HirPatternKind, HirStmt, HirTypeDecl, HirVariant, HoleId, LocalId, LocalKind,
    ModuleId, ModuleTarget, NominalTypeId, OpaqueKind, ParameterMode, Type, TypeKind, TypeParamId,
    TypeTable, UnaryOp, ValueRef, Visibility,
};

use crate::model::{
    CheckResult, CheckedBlock, CheckedExpr, CheckedExprKind, CheckedFieldInit, CheckedFunction,
    CheckedLocal, CheckedMatchArm, CheckedModule, CheckedParameter, CheckedPattern,
    CheckedPatternKind, CheckedProgram, CheckedSignature, CheckedStmt,
    ElseBranch as CheckedElseBranch, HoleBinding, HoleCandidate, HoleFunction, HoleObligation,
    TypedHole,
};

const MAX_DIAGNOSTICS: usize = 1_000;
const MAX_EXHAUSTIVENESS_STEPS: usize = 4_096;
const MAX_INSTANCES_PER_DEFINITION: usize = 256;
const MAX_INSTANTIATION_DEPTH: usize = 32;
const MAX_TOTAL_INSTANCES: usize = 20_000;

#[derive(Debug, Clone, Copy)]
struct CoverageLimitExceeded;

pub(crate) fn check(analysis: &Analysis) -> CheckResult {
    let mut diagnostics = DiagnosticSink::default();
    if analysis.has_errors() {
        for diagnostic in &analysis.diagnostics {
            diagnostics.push(diagnostic.clone());
        }
        return finish(diagnostics, None, BTreeMap::new());
    }

    let Some(signatures) = build_signatures(analysis, &mut diagnostics) else {
        return finish(diagnostics, None, BTreeMap::new());
    };
    let context = CheckContext {
        analysis,
        signatures,
    };
    let mut checked_types = analysis.types.clone();
    let declarations = analysis
        .modules
        .iter()
        .flat_map(|module| module.types.iter())
        .map(|declaration| (declaration.id, declaration.clone()))
        .collect::<BTreeMap<_, _>>();
    let layout_roots = declarations
        .values()
        .filter(|declaration| declaration.type_parameters.is_empty())
        .filter_map(|declaration| {
            checked_types
                .nominal_type(declaration.id)
                .map(|ty| (ty, declaration.name_span.clone()))
        })
        .collect::<Vec<_>>();
    let mut draft = ProgramDraft {
        modules: analysis
            .modules
            .iter()
            .map(|module| ModuleDraft {
                id: module.id,
                source_path: module.source_path.clone(),
                path: module.path.clone(),
                functions: Vec::new(),
            })
            .collect(),
        types: TypeTable::default(),
        type_declarations: analysis
            .modules
            .iter()
            .flat_map(|module| {
                module
                    .types
                    .iter()
                    .filter(|declaration| declaration.kind != scatto_hir::TypeDeclKind::Alias)
                    .cloned()
            })
            .collect(),
    };
    let mut instantiations = Instantiations::new(analysis);
    let mut holes = BTreeMap::new();

    for module in &analysis.modules {
        for function in &module.functions {
            let generic = !function.signature.type_parameters.is_empty();
            let checker = FunctionChecker::new(
                &context,
                &mut checked_types,
                function,
                &mut diagnostics,
                &mut instantiations,
                &mut holes,
                CheckSpec {
                    output_id: function.id,
                    display_name: function.name.clone(),
                    substitutions: BTreeMap::new(),
                    stack: Vec::new(),
                    request_instances: !generic,
                    report_unused_effects: true,
                },
            );
            let checked = checker.check();
            if !generic {
                draft.modules[module.id.as_u32() as usize]
                    .functions
                    .push(checked);
            }
        }
        for import in &module.imports {
            if !import.used && !import.alias.starts_with('_') {
                diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E2013,
                    format!("import `{}` is unused", import.alias),
                    Some(import.alias_span.clone()),
                ));
            }
        }
    }

    while let Some(request) = instantiations.queue.pop_front() {
        let Some(template) = analysis.function(request.template) else {
            diagnostics.push(Diagnostic::error(
                DiagnosticCode::E9001,
                "generic instantiation references a missing template",
                None,
            ));
            continue;
        };
        let Some(signature) = context.signatures.get(&request.template) else {
            diagnostics.push(Diagnostic::error(
                DiagnosticCode::E9001,
                "generic instantiation references a missing signature",
                None,
            ));
            continue;
        };
        if signature.type_parameters.len() != request.arguments.len() {
            diagnostics.push(Diagnostic::error(
                DiagnosticCode::E9001,
                "generic instantiation argument count does not match its template",
                None,
            ));
            continue;
        }
        let substitutions = signature
            .type_parameters
            .iter()
            .zip(request.arguments.iter().copied())
            .map(|(parameter, argument)| (parameter.id, argument))
            .collect();
        let display_name = specialized_name(&checked_types, &template.name, &request.arguments);
        let checker = FunctionChecker::new(
            &context,
            &mut checked_types,
            template,
            &mut diagnostics,
            &mut instantiations,
            &mut holes,
            CheckSpec {
                output_id: request.id,
                display_name,
                substitutions,
                stack: request.stack,
                request_instances: true,
                report_unused_effects: false,
            },
        );
        let checked = checker.check();
        draft.modules[template.id.module().as_u32() as usize]
            .functions
            .push(checked);
    }

    let mut local_layout_roots = Vec::new();
    for module in &draft.modules {
        for function in &module.functions {
            for local in &function.locals {
                if let Some(ty) = local.ty.public() {
                    if ty != Type::Error && !type_is_concrete(&checked_types, ty) {
                        diagnostics.push(Diagnostic::error(
                            DiagnosticCode::E2002,
                            "unresolved type parameter survived into checked locals",
                            Some(local.span.clone()),
                        ));
                    }
                    local_layout_roots.push((ty, local.span.clone()));
                }
            }
            if let Some(return_type) = function.return_type.public() {
                if return_type != Type::Error && !type_is_concrete(&checked_types, return_type) {
                    diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2002,
                        "unresolved type parameter survived into a checked signature",
                        Some(function.name_span.clone()),
                    ));
                }
                local_layout_roots.push((return_type, function.name_span.clone()));
            }
        }
    }
    local_layout_roots.extend(layout_roots);
    crate::layout::validate_aggregate_layouts(
        &mut checked_types,
        &declarations,
        &local_layout_roots,
        &mut diagnostics,
    );

    if diagnostics.has_errors() {
        return finish(diagnostics, None, holes);
    }

    draft.types = checked_types;
    match draft.into_public() {
        Ok(program) => finish(diagnostics, Some(program), holes),
        Err(span) => {
            diagnostics.push(Diagnostic::error(
                DiagnosticCode::E9001,
                "checked AST contains an unresolved internal type",
                Some(span),
            ));
            finish(diagnostics, None, holes)
        }
    }
}

fn finish(
    mut diagnostics: DiagnosticSink,
    program: Option<CheckedProgram>,
    holes: BTreeMap<HoleId, TypedHole>,
) -> CheckResult {
    diagnostics.sort();
    CheckResult {
        program,
        diagnostics: diagnostics.items,
        holes: holes.into_values().collect(),
    }
}

#[derive(Default)]
pub(crate) struct DiagnosticSink {
    items: Vec<Diagnostic>,
    limit_reported: bool,
}

impl DiagnosticSink {
    pub(crate) fn push(&mut self, diagnostic: Diagnostic) {
        if self.items.len() < MAX_DIAGNOSTICS {
            self.items.push(diagnostic);
        } else if !self.limit_reported {
            self.limit_reported = true;
            self.items.push(Diagnostic::error(
                DiagnosticCode::E0004,
                "type-check diagnostic limit reached",
                None,
            ));
        }
    }

    fn has_errors(&self) -> bool {
        self.items
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error)
    }

    fn error_count(&self) -> usize {
        self.items
            .iter()
            .filter(|diagnostic| diagnostic.severity == Severity::Error)
            .count()
    }

    fn sort(&mut self) {
        self.items
            .sort_by(|left, right| diagnostic_key(left).cmp(&diagnostic_key(right)));
    }
}

fn diagnostic_key(diagnostic: &Diagnostic) -> (&str, usize, usize, &'static str) {
    match &diagnostic.primary {
        Some(span) => (
            span.path(),
            span.start_byte(),
            span.end_byte(),
            diagnostic.code.as_str(),
        ),
        None => ("", 0, 0, diagnostic.code.as_str()),
    }
}

#[derive(Debug, Clone)]
struct SignatureInfo {
    is_async: bool,
    type_parameters: Vec<scatto_hir::TypeParameter>,
    parameter_types: Vec<Type>,
    return_type: Type,
    effects: Vec<Effect>,
    name_span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct InstanceKey {
    template: FunctionId,
    arguments: Vec<Type>,
}

#[derive(Debug, Clone)]
struct InstantiationFrame {
    template: FunctionId,
    arguments: Vec<Type>,
    span: Span,
}

struct InstanceRequest {
    id: FunctionId,
    template: FunctionId,
    arguments: Vec<Type>,
    stack: Vec<InstantiationFrame>,
}

struct Instantiations {
    ids: BTreeMap<InstanceKey, FunctionId>,
    queue: VecDeque<InstanceRequest>,
    next_index: BTreeMap<ModuleId, u32>,
    per_definition: BTreeMap<FunctionId, usize>,
    total: usize,
}

impl Instantiations {
    fn new(analysis: &Analysis) -> Self {
        Self {
            ids: BTreeMap::new(),
            queue: VecDeque::new(),
            next_index: analysis
                .modules
                .iter()
                .map(|module| (module.id, module.functions.len() as u32))
                .collect(),
            per_definition: BTreeMap::new(),
            total: 0,
        }
    }

    fn request(
        &mut self,
        template: FunctionId,
        arguments: Vec<Type>,
        types: &TypeTable,
        caller_stack: &[InstantiationFrame],
        span: &Span,
        diagnostics: &mut DiagnosticSink,
    ) -> Option<FunctionId> {
        let key = InstanceKey {
            template,
            arguments: arguments.clone(),
        };
        if let Some(id) = self.ids.get(&key) {
            return Some(*id);
        }
        let depth = caller_stack.len() + 1;
        if depth > MAX_INSTANTIATION_DEPTH {
            diagnostics.push(instantiation_limit(
                types,
                span,
                format!(
                    "generic instantiation exceeds the {MAX_INSTANTIATION_DEPTH}-level depth limit"
                ),
                template,
                caller_stack,
            ));
            return None;
        }
        if let Some(previous) = caller_stack
            .iter()
            .rev()
            .find(|frame| frame.template == template)
            && type_list_weight(types, &arguments) > type_list_weight(types, &previous.arguments)
        {
            diagnostics.push(instantiation_limit(
                types,
                span,
                "polymorphic recursion expands the instantiated type".to_owned(),
                template,
                caller_stack,
            ));
            return None;
        }
        let definition_count = self.per_definition.entry(template).or_default();
        if *definition_count >= MAX_INSTANCES_PER_DEFINITION {
            diagnostics.push(instantiation_limit(
                types,
                span,
                format!(
                    "generic definition exceeds the {MAX_INSTANCES_PER_DEFINITION}-instance limit"
                ),
                template,
                caller_stack,
            ));
            return None;
        }
        if self.total >= MAX_TOTAL_INSTANCES {
            diagnostics.push(instantiation_limit(
                types,
                span,
                format!(
                    "package exceeds the {MAX_TOTAL_INSTANCES}-instance monomorphization limit"
                ),
                template,
                caller_stack,
            ));
            return None;
        }
        let module = template.module();
        let index = self.next_index.entry(module).or_insert(0);
        let id = FunctionId::new(module, *index);
        *index += 1;
        *definition_count += 1;
        self.total += 1;
        self.ids.insert(key, id);
        let mut stack = caller_stack.to_vec();
        stack.push(InstantiationFrame {
            template,
            arguments: arguments.clone(),
            span: span.clone(),
        });
        self.queue.push_back(InstanceRequest {
            id,
            template,
            arguments,
            stack,
        });
        Some(id)
    }
}

fn instantiation_limit(
    types: &TypeTable,
    span: &Span,
    message: String,
    template: FunctionId,
    caller_stack: &[InstantiationFrame],
) -> Diagnostic {
    let mut diagnostic = Diagnostic::error(DiagnosticCode::E2020, message, Some(span.clone()));
    diagnostic.actual = Some(format!(
        "template function {} in module {}",
        template.index(),
        template.module().as_u32()
    ));
    diagnostic.related = caller_stack
        .iter()
        .map(|frame| RelatedDiagnostic {
            span: frame.span.clone(),
            message: format!(
                "instantiated function {} with [{}]",
                frame.template.index(),
                frame
                    .arguments
                    .iter()
                    .map(|argument| types.name(*argument))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        })
        .collect();
    diagnostic
}

fn type_weight(types: &TypeTable, ty: Type, depth: usize) -> usize {
    if depth >= 128 {
        return usize::MAX;
    }
    let nested = |elements: &[Type]| {
        elements.iter().fold(1usize, |total, element| {
            total.saturating_add(type_weight(types, *element, depth + 1))
        })
    };
    match types.kind(ty) {
        TypeKind::Tuple(elements) => nested(elements),
        TypeKind::Option(payload) => 1usize.saturating_add(type_weight(types, *payload, depth + 1)),
        TypeKind::Result(ok, error) => 1usize
            .saturating_add(type_weight(types, *ok, depth + 1))
            .saturating_add(type_weight(types, *error, depth + 1)),
        TypeKind::Array(element) => 1usize.saturating_add(type_weight(types, *element, depth + 1)),
        TypeKind::Task(payload) => 1usize.saturating_add(type_weight(types, *payload, depth + 1)),
        TypeKind::Map(key, value) => 1usize
            .saturating_add(type_weight(types, *key, depth + 1))
            .saturating_add(type_weight(types, *value, depth + 1)),
        TypeKind::Nominal { arguments, .. } => nested(arguments),
        TypeKind::Error
        | TypeKind::Unit
        | TypeKind::Bool
        | TypeKind::Integer { .. }
        | TypeKind::Float { .. }
        | TypeKind::NumericError
        | TypeKind::String
        | TypeKind::Bytes
        | TypeKind::TextError
        | TypeKind::CharsetError
        | TypeKind::IndexError
        | TypeKind::CollectionError
        | TypeKind::FsError
        | TypeKind::EnvError
        | TypeKind::RandomError
        | TypeKind::JsonValue
        | TypeKind::JsonError
        | TypeKind::CompressError
        | TypeKind::ProcessError
        | TypeKind::TomlError
        | TypeKind::TomlSchemaError
        | TypeKind::HtmlDocument
        | TypeKind::HtmlNode
        | TypeKind::HtmlError
        | TypeKind::RegexPattern
        | TypeKind::RegexError
        | TypeKind::PathError
        | TypeKind::TaskError
        | TypeKind::Opaque(_)
        | TypeKind::Resource(_)
        | TypeKind::Parameter(_) => 1,
    }
}

fn type_list_weight(types: &TypeTable, items: &[Type]) -> usize {
    items.iter().fold(0usize, |total, item| {
        total.saturating_add(type_weight(types, *item, 0))
    })
}

#[derive(Debug)]
struct CallInference {
    substitutions: BTreeMap<TypeParamId, Type>,
}

impl CallInference {
    fn new(_parameters: &[scatto_hir::TypeParameter]) -> Self {
        Self {
            substitutions: BTreeMap::new(),
        }
    }

    fn bind_explicit(&mut self, parameters: &[scatto_hir::TypeParameter], arguments: &[Type]) {
        self.substitutions = parameters
            .iter()
            .zip(arguments)
            .map(|(parameter, argument)| (parameter.id, *argument))
            .collect();
    }

    fn unify(&mut self, pattern: Type, actual: Type, types: &TypeTable) {
        if pattern == actual {
            return;
        }
        match (types.kind(pattern), types.kind(actual)) {
            (TypeKind::Parameter(parameter), _) => {
                if let Some(existing) = self.substitutions.get(parameter).copied() {
                    if existing != pattern {
                        self.unify(existing, actual, types);
                    }
                } else {
                    self.substitutions.insert(*parameter, actual);
                }
            }
            (TypeKind::Tuple(pattern), TypeKind::Tuple(actual)) => {
                for (pattern, actual) in pattern.iter().zip(actual) {
                    self.unify(*pattern, *actual, types);
                }
            }
            (TypeKind::Option(pattern), TypeKind::Option(actual)) => {
                self.unify(*pattern, *actual, types);
            }
            (
                TypeKind::Result(pattern_ok, pattern_error),
                TypeKind::Result(actual_ok, actual_error),
            ) => {
                self.unify(*pattern_ok, *actual_ok, types);
                self.unify(*pattern_error, *actual_error, types);
            }
            (TypeKind::Array(pattern), TypeKind::Array(actual)) => {
                self.unify(*pattern, *actual, types);
            }
            (
                TypeKind::Map(pattern_key, pattern_value),
                TypeKind::Map(actual_key, actual_value),
            ) => {
                self.unify(*pattern_key, *actual_key, types);
                self.unify(*pattern_value, *actual_value, types);
            }
            (
                TypeKind::Nominal {
                    declaration: pattern_declaration,
                    arguments: pattern_arguments,
                },
                TypeKind::Nominal {
                    declaration: actual_declaration,
                    arguments: actual_arguments,
                },
            ) if pattern_declaration == actual_declaration
                && pattern_arguments.len() == actual_arguments.len() =>
            {
                for (pattern, actual) in pattern_arguments.iter().zip(actual_arguments) {
                    self.unify(*pattern, *actual, types);
                }
            }
            _ => {}
        }
    }

    fn substitute(&mut self, types: &mut TypeTable, ty: Type) -> Type {
        types.substitute(ty, &self.substitutions)
    }

    fn unresolved(&self, types: &TypeTable, ty: Type) -> bool {
        match types.kind(ty) {
            TypeKind::Parameter(parameter) => !self.substitutions.contains_key(parameter),
            TypeKind::Tuple(elements) => elements
                .iter()
                .any(|element| self.unresolved(types, *element)),
            TypeKind::Option(payload) => self.unresolved(types, *payload),
            TypeKind::Result(ok, error) => {
                self.unresolved(types, *ok) || self.unresolved(types, *error)
            }
            TypeKind::Array(element) => self.unresolved(types, *element),
            TypeKind::Task(payload) => self.unresolved(types, *payload),
            TypeKind::Map(key, value) => {
                self.unresolved(types, *key) || self.unresolved(types, *value)
            }
            TypeKind::Nominal { arguments, .. } => arguments
                .iter()
                .any(|argument| self.unresolved(types, *argument)),
            TypeKind::Error
            | TypeKind::Unit
            | TypeKind::Bool
            | TypeKind::Integer { .. }
            | TypeKind::Float { .. }
            | TypeKind::NumericError
            | TypeKind::String
            | TypeKind::Bytes
            | TypeKind::TextError
            | TypeKind::CharsetError
            | TypeKind::IndexError
            | TypeKind::CollectionError
            | TypeKind::FsError
            | TypeKind::EnvError
            | TypeKind::RandomError
            | TypeKind::JsonValue
            | TypeKind::JsonError
            | TypeKind::CompressError
            | TypeKind::ProcessError
            | TypeKind::TomlError
            | TypeKind::TomlSchemaError
            | TypeKind::HtmlDocument
            | TypeKind::HtmlNode
            | TypeKind::HtmlError
            | TypeKind::RegexPattern
            | TypeKind::RegexError
            | TypeKind::PathError
            | TypeKind::TaskError
            | TypeKind::Opaque(_)
            | TypeKind::Resource(_) => false,
        }
    }
}

fn type_is_concrete(types: &TypeTable, ty: Type) -> bool {
    match types.kind(ty) {
        TypeKind::Tuple(elements) => elements
            .iter()
            .all(|element| type_is_concrete(types, *element)),
        TypeKind::Option(payload) => type_is_concrete(types, *payload),
        TypeKind::Result(ok, error) => {
            type_is_concrete(types, *ok) && type_is_concrete(types, *error)
        }
        TypeKind::Array(element) => type_is_concrete(types, *element),
        TypeKind::Task(payload) => type_is_concrete(types, *payload),
        TypeKind::Map(key, value) => {
            type_is_concrete(types, *key) && type_is_concrete(types, *value)
        }
        TypeKind::Nominal { arguments, .. } => arguments
            .iter()
            .all(|argument| type_is_concrete(types, *argument)),
        TypeKind::Parameter(_) | TypeKind::Error => false,
        TypeKind::Unit
        | TypeKind::Bool
        | TypeKind::Integer { .. }
        | TypeKind::Float { .. }
        | TypeKind::NumericError
        | TypeKind::String
        | TypeKind::Bytes
        | TypeKind::TextError
        | TypeKind::CharsetError
        | TypeKind::IndexError
        | TypeKind::CollectionError
        | TypeKind::FsError
        | TypeKind::EnvError
        | TypeKind::RandomError
        | TypeKind::JsonValue
        | TypeKind::JsonError
        | TypeKind::CompressError
        | TypeKind::ProcessError
        | TypeKind::TomlError
        | TypeKind::TomlSchemaError
        | TypeKind::HtmlDocument
        | TypeKind::HtmlNode
        | TypeKind::HtmlError
        | TypeKind::RegexPattern
        | TypeKind::RegexError
        | TypeKind::PathError
        | TypeKind::TaskError
        | TypeKind::Opaque(_)
        | TypeKind::Resource(_) => true,
    }
}

// The runtime JSON document nesting limit is 128. Keep the target schema
// shallower because its ABI root descriptors and async result wrappers add
// their own managed nodes around the decoded value.
const JSON_CODEC_MAX_TYPE_DEPTH: usize = 124;
const JSON_CODEC_MAX_DESCRIPTOR_BYTES: usize = 1024 * 1024;
const JSON_CODEC_DESCRIPTOR_NODE_BYTES: usize = 40;
const JSON_CODEC_DESCRIPTOR_EDGE_BYTES: usize = 16;
// Account for Result<T, JsonError> and the six managed JsonError variants.
const JSON_CODEC_RESULT_ROOT_BYTES: usize = 2 * JSON_CODEC_DESCRIPTOR_NODE_BYTES
    + 4 * JSON_CODEC_DESCRIPTOR_EDGE_BYTES
    + 6 * (JSON_CODEC_DESCRIPTOR_NODE_BYTES + 2 * JSON_CODEC_DESCRIPTOR_EDGE_BYTES);
const JSON_CODEC_MAX_TYPE_NODES: usize =
    JSON_CODEC_MAX_DESCRIPTOR_BYTES / JSON_CODEC_DESCRIPTOR_NODE_BYTES;
const JSON_CODEC_MAX_RECORD_FIELDS: usize = 128;
const JSON_CODEC_MAX_ENUM_VARIANTS: usize = 128;
const JSON_CODEC_MAX_ENUM_PAYLOAD_FIELDS: usize = 128;

#[derive(Default)]
struct JsonCodecWork {
    nodes: usize,
    substitution_nodes: usize,
    descriptor_bytes: usize,
    active_nominals: BTreeSet<Type>,
    profile: JsonCodecProfile,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum JsonCodecProfile {
    #[default]
    General,
    ServiceContractV1,
}

impl JsonCodecProfile {
    const fn max_type_depth(self) -> usize {
        match self {
            Self::General => JSON_CODEC_MAX_TYPE_DEPTH - 1,
            Self::ServiceContractV1 => 32,
        }
    }

    const fn is_service(self) -> bool {
        matches!(self, Self::ServiceContractV1)
    }
}

fn validate_service_contract_identifier(identifier: &str) -> Result<(), String> {
    let bytes = identifier.as_bytes();
    let valid_start = bytes
        .first()
        .is_some_and(|byte| byte.is_ascii_alphabetic() || *byte == b'_');
    let valid_rest = bytes
        .iter()
        .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_');
    if identifier.len() > 128 || !valid_start || !valid_rest {
        return Err(format!(
            "identifier {identifier} must match [A-Za-z_][A-Za-z0-9_]* and be at most 128 bytes"
        ));
    }
    Ok(())
}

fn preflight_json_codec_type(
    types: &TypeTable,
    ty: Type,
    depth: usize,
    nodes: &mut usize,
) -> Result<bool, String> {
    if depth >= JSON_CODEC_MAX_TYPE_DEPTH {
        return Err(format!(
            "type nesting exceeds the {JSON_CODEC_MAX_TYPE_DEPTH}-level limit"
        ));
    }
    *nodes = (*nodes).saturating_add(1);
    if *nodes > JSON_CODEC_MAX_TYPE_NODES {
        return Err(format!(
            "type argument exceeds the {JSON_CODEC_MAX_TYPE_NODES}-node limit"
        ));
    }
    match types.kind(ty) {
        TypeKind::Parameter(_) => Ok(true),
        TypeKind::Tuple(elements) => {
            let mut has_parameter = false;
            for element in elements {
                has_parameter |= preflight_json_codec_type(types, *element, depth + 1, nodes)?;
            }
            Ok(has_parameter)
        }
        TypeKind::Option(payload) | TypeKind::Array(payload) | TypeKind::Task(payload) => {
            preflight_json_codec_type(types, *payload, depth + 1, nodes)
        }
        TypeKind::Result(ok, error) | TypeKind::Map(ok, error) => {
            let has_parameter = preflight_json_codec_type(types, *ok, depth + 1, nodes)?;
            Ok(preflight_json_codec_type(types, *error, depth + 1, nodes)? || has_parameter)
        }
        TypeKind::Nominal { arguments, .. } => {
            let mut has_parameter = false;
            for argument in arguments {
                has_parameter |= preflight_json_codec_type(types, *argument, depth + 1, nodes)?;
            }
            Ok(has_parameter)
        }
        TypeKind::Error
        | TypeKind::Unit
        | TypeKind::Bool
        | TypeKind::Integer { .. }
        | TypeKind::Float { .. }
        | TypeKind::NumericError
        | TypeKind::String
        | TypeKind::Bytes
        | TypeKind::TextError
        | TypeKind::CharsetError
        | TypeKind::IndexError
        | TypeKind::CollectionError
        | TypeKind::Resource(_)
        | TypeKind::FsError
        | TypeKind::EnvError
        | TypeKind::RandomError
        | TypeKind::JsonValue
        | TypeKind::JsonError
        | TypeKind::CompressError
        | TypeKind::ProcessError
        | TypeKind::TomlError
        | TypeKind::TomlSchemaError
        | TypeKind::HtmlDocument
        | TypeKind::HtmlNode
        | TypeKind::HtmlError
        | TypeKind::RegexPattern
        | TypeKind::RegexError
        | TypeKind::PathError
        | TypeKind::TaskError
        | TypeKind::Opaque(_) => Ok(false),
    }
}

impl JsonCodecWork {
    fn charge_bytes(&mut self, bytes: usize) -> Result<(), String> {
        // Descriptor records are pointer-aligned. Round each metadata block
        // independently so the budget includes padding instead of assuming
        // densely packed field and variant names.
        let aligned_bytes = bytes.saturating_add(7) & !7;
        self.descriptor_bytes = self.descriptor_bytes.saturating_add(aligned_bytes);
        self.check_budget()
    }

    fn charge_node(&mut self) -> Result<(), String> {
        self.nodes = self.nodes.saturating_add(1);
        self.descriptor_bytes = self
            .descriptor_bytes
            .saturating_add(JSON_CODEC_DESCRIPTOR_NODE_BYTES);
        self.check_budget()
    }

    fn check_budget(&self) -> Result<(), String> {
        if self.nodes > JSON_CODEC_MAX_TYPE_NODES {
            return Err(format!(
                "type descriptor exceeds the {JSON_CODEC_MAX_TYPE_NODES}-node limit"
            ));
        }
        if self.descriptor_bytes > JSON_CODEC_MAX_DESCRIPTOR_BYTES {
            return Err(format!(
                "type descriptor exceeds the {JSON_CODEC_MAX_DESCRIPTOR_BYTES}-byte limit"
            ));
        }
        Ok(())
    }

    fn guard_substitution_input(
        &mut self,
        types: &TypeTable,
        ty: Type,
        depth: usize,
    ) -> Result<bool, String> {
        preflight_json_codec_type(types, ty, depth, &mut self.substitution_nodes)
    }
}

/// Validate the finite type tree that the native JSON codec must describe.
/// The returned boolean says that this type's wire representation can itself
/// be JSON null; Option uses it to reject ambiguous None/Some encodings.
fn validate_json_codec_type(
    types: &mut TypeTable,
    analysis: &Analysis,
    ty: Type,
    depth: usize,
    work: &mut JsonCodecWork,
) -> Result<bool, String> {
    let max_depth = work.profile.max_type_depth();
    if depth > max_depth {
        return Err(format!("type nesting exceeds the {max_depth}-level limit"));
    }
    work.charge_node()?;

    match types.kind(ty).clone() {
        TypeKind::Unit if !work.profile.is_service() => Ok(true),
        TypeKind::Unit => Err("Unit is not part of ServiceContract v1".to_owned()),
        TypeKind::Bool | TypeKind::String | TypeKind::Bytes => Ok(false),
        TypeKind::Integer { bits, signed }
            if matches!(bits, 8 | 16 | 32 | 64)
                && (!work.profile.is_service() || (signed && matches!(bits, 32 | 64))) =>
        {
            Ok(false)
        }
        TypeKind::Float { bits } if matches!(bits, 32 | 64) => {
            if !work.profile.is_service() || bits == 64 {
                Ok(false)
            } else {
                Err("only F64 is part of ServiceContract v1".to_owned())
            }
        }
        TypeKind::Integer { .. } if work.profile.is_service() => {
            Err("integer width is not part of ServiceContract v1".to_owned())
        }
        TypeKind::Float { .. } if work.profile.is_service() => {
            Err("only F64 is part of ServiceContract v1".to_owned())
        }
        TypeKind::Integer { .. } | TypeKind::Float { .. } => {
            Err("numeric width is not supported".to_owned())
        }
        TypeKind::JsonValue if work.profile.is_service() => {
            Err("dynamic Value is not part of ServiceContract v1".to_owned())
        }
        TypeKind::JsonValue => {
            // Its inline native representation has a separate GC pointer node.
            work.charge_bytes(JSON_CODEC_DESCRIPTOR_NODE_BYTES + JSON_CODEC_DESCRIPTOR_EDGE_BYTES)?;
            Ok(true)
        }
        TypeKind::Array(element) => {
            work.charge_bytes(JSON_CODEC_DESCRIPTOR_EDGE_BYTES)?;
            validate_json_codec_type(types, analysis, element, depth + 1, work)?;
            Ok(false)
        }
        TypeKind::Map(key, value) => {
            if key != Type::String {
                return Err("Map keys must be exactly String".to_owned());
            }
            work.charge_bytes(JSON_CODEC_DESCRIPTOR_EDGE_BYTES.saturating_mul(2))?;
            validate_json_codec_type(types, analysis, key, depth + 1, work)?;
            validate_json_codec_type(types, analysis, value, depth + 1, work)?;
            Ok(false)
        }
        TypeKind::Tuple(elements) => {
            if work.profile.is_service() {
                return Err("tuple types are not part of ServiceContract v1".to_owned());
            }
            for element in elements {
                work.charge_bytes(JSON_CODEC_DESCRIPTOR_EDGE_BYTES)?;
                validate_json_codec_type(types, analysis, element, depth + 1, work)?;
            }
            Ok(false)
        }
        TypeKind::Option(payload) => {
            work.charge_bytes(JSON_CODEC_DESCRIPTOR_EDGE_BYTES)?;
            if validate_json_codec_type(types, analysis, payload, depth + 1, work)? {
                return Err(
                    "Option payloads that can encode null are ambiguous on the JSON wire"
                        .to_owned(),
                );
            }
            Ok(true)
        }
        TypeKind::Result(ok, error) => {
            if work.profile.is_service() {
                return Err("Result types are not part of ServiceContract v1".to_owned());
            }
            // In the GC descriptor each variant takes one record and one
            // payload edge. The decoder additionally stores the tag names.
            work.charge_bytes(
                JSON_CODEC_DESCRIPTOR_EDGE_BYTES
                    .saturating_mul(4)
                    .saturating_add("Ok".len())
                    .saturating_add("Err".len()),
            )?;
            validate_json_codec_type(types, analysis, ok, depth + 1, work)?;
            validate_json_codec_type(types, analysis, error, depth + 1, work)?;
            Ok(false)
        }
        TypeKind::Nominal {
            declaration,
            arguments,
        } => {
            if !work.active_nominals.insert(ty) {
                return Err("recursive nominal type graphs are not supported".to_owned());
            }
            let result = (|| {
                let Some(info) = analysis.type_decl(declaration) else {
                    return Err("nominal type declaration is unavailable".to_owned());
                };
                if info.visibility != Visibility::Public {
                    return Err("nominal types must be public".to_owned());
                }
                if work.profile.is_service() {
                    validate_service_contract_identifier(&info.name)?;
                }
                work.charge_bytes(info.name.len())?;
                if info.type_parameters.len() != arguments.len() {
                    return Err("nominal type arguments are not fully resolved".to_owned());
                }

                let mut substitutions = BTreeMap::new();
                for (parameter, argument) in
                    info.type_parameters.iter().zip(arguments.iter().copied())
                {
                    substitutions.insert(parameter.id, argument);
                }
                for argument in &arguments {
                    work.charge_bytes(JSON_CODEC_DESCRIPTOR_EDGE_BYTES)?;
                    validate_json_codec_type(types, analysis, *argument, depth + 1, work)?;
                }

                match info.kind {
                    scatto_hir::TypeDeclKind::Struct => {
                        if info.fields.len() > JSON_CODEC_MAX_RECORD_FIELDS {
                            return Err(format!(
                                "record has more than {JSON_CODEC_MAX_RECORD_FIELDS} fields"
                            ));
                        }
                        for field in &info.fields {
                            if work.profile.is_service() {
                                validate_service_contract_identifier(&field.name)?;
                            }
                            if field.visibility != Visibility::Public {
                                return Err(format!(
                                    "record field `{}` must be public",
                                    field.name
                                ));
                            }
                            work.charge_bytes(
                                JSON_CODEC_DESCRIPTOR_EDGE_BYTES.saturating_add(field.name.len()),
                            )?;
                            work.guard_substitution_input(types, field.ty, depth + 1)?;
                            let field_type = types.substitute(field.ty, &substitutions);
                            validate_json_codec_type(types, analysis, field_type, depth + 1, work)?;
                        }
                        Ok(false)
                    }
                    scatto_hir::TypeDeclKind::Enum => {
                        if info.variants.is_empty() {
                            return Err("uninhabited enums are not supported".to_owned());
                        }
                        if info.variants.len() > JSON_CODEC_MAX_ENUM_VARIANTS {
                            return Err(format!(
                                "enum has more than {JSON_CODEC_MAX_ENUM_VARIANTS} variants"
                            ));
                        }
                        for variant in &info.variants {
                            if work.profile.is_service() && variant.payload.len() > 1 {
                                return Err(format!(
                                    "ServiceContract enum variant {} may have at most one payload",
                                    variant.name
                                ));
                            }
                            if variant.payload.len() > JSON_CODEC_MAX_ENUM_PAYLOAD_FIELDS {
                                return Err(format!(
                                    "enum variant `{}` has more than {JSON_CODEC_MAX_ENUM_PAYLOAD_FIELDS} payload fields",
                                    variant.name
                                ));
                            }
                            if work.profile.is_service() {
                                validate_service_contract_identifier(&variant.name)?;
                            }
                            work.charge_bytes(
                                JSON_CODEC_DESCRIPTOR_EDGE_BYTES.saturating_add(variant.name.len()),
                            )?;
                            for payload in &variant.payload {
                                work.charge_bytes(JSON_CODEC_DESCRIPTOR_EDGE_BYTES)?;
                                work.guard_substitution_input(types, *payload, depth + 1)?;
                                let payload_type = types.substitute(*payload, &substitutions);
                                validate_json_codec_type(
                                    types,
                                    analysis,
                                    payload_type,
                                    depth + 1,
                                    work,
                                )?;
                            }
                        }
                        Ok(false)
                    }
                    scatto_hir::TypeDeclKind::Distinct => {
                        let Some(underlying) = info.underlying_type else {
                            return Err("distinct type has no underlying type".to_owned());
                        };
                        work.charge_bytes(JSON_CODEC_DESCRIPTOR_EDGE_BYTES)?;
                        work.guard_substitution_input(types, underlying, depth + 1)?;
                        let underlying = types.substitute(underlying, &substitutions);
                        if work.profile.is_service()
                            && !matches!(
                                types.kind(underlying),
                                TypeKind::String
                                    | TypeKind::Integer {
                                        bits: 32 | 64,
                                        signed: true
                                    }
                            )
                        {
                            return Err(
                                "distinct types must wrap String, I32, or I64 in ServiceContract v1"
                                    .to_owned(),
                            );
                        }
                        if let Some(refinement) = &info.refinement {
                            if refinement.constraints.is_empty()
                                || refinement.constraints.iter().any(|constraint| {
                                    constraint.subject != scatto_hir::RefinementSubject::Value
                                })
                                || !matches!(
                                    types.kind(underlying),
                                    TypeKind::Integer {
                                        bits: 8 | 16 | 32 | 64,
                                        ..
                                    }
                                )
                            {
                                return Err(
                                    "refinements must constrain a supported fixed-width integer value"
                                        .to_owned(),
                                );
                            }
                            if work.profile.is_service()
                                && !matches!(
                                    types.kind(underlying),
                                    TypeKind::Integer {
                                        bits: 32 | 64,
                                        signed: true
                                    }
                                )
                            {
                                return Err(
                                    "ServiceContract refinements require signed I32 or I64"
                                        .to_owned(),
                                );
                            }
                            for _ in &refinement.constraints {
                                work.charge_bytes(40)?;
                            }
                        }
                        validate_json_codec_type(types, analysis, underlying, depth + 1, work)
                    }
                    scatto_hir::TypeDeclKind::Alias => {
                        Err("transparent aliases must resolve before codec checking".to_owned())
                    }
                }
            })();
            work.active_nominals.remove(&ty);
            result
        }
        TypeKind::Error | TypeKind::Parameter(_) => {
            Err("type argument is not fully concrete".to_owned())
        }
        TypeKind::Resource(_) | TypeKind::Task(_) => {
            Err("affine resources and tasks are not serializable".to_owned())
        }
        TypeKind::NumericError
        | TypeKind::TextError
        | TypeKind::CharsetError
        | TypeKind::IndexError
        | TypeKind::CollectionError
        | TypeKind::FsError
        | TypeKind::EnvError
        | TypeKind::RandomError
        | TypeKind::JsonError
        | TypeKind::CompressError
        | TypeKind::ProcessError
        | TypeKind::TomlError
        | TypeKind::TomlSchemaError
        | TypeKind::HtmlDocument
        | TypeKind::HtmlNode
        | TypeKind::HtmlError
        | TypeKind::RegexPattern
        | TypeKind::RegexError
        | TypeKind::PathError
        | TypeKind::TaskError
        | TypeKind::Opaque(_) => {
            Err("opaque or adapter-owned types are not serializable".to_owned())
        }
    }
}

fn specialized_name(types: &TypeTable, name: &str, arguments: &[Type]) -> String {
    let arguments = arguments
        .iter()
        .map(|argument| types.name(*argument))
        .collect::<Vec<_>>()
        .join(", ");
    format!("{name}<{arguments}>")
}

struct CheckContext<'a> {
    analysis: &'a Analysis,
    signatures: BTreeMap<FunctionId, SignatureInfo>,
}

fn build_signatures(
    analysis: &Analysis,
    diagnostics: &mut DiagnosticSink,
) -> Option<BTreeMap<FunctionId, SignatureInfo>> {
    let mut signatures = BTreeMap::new();
    for module in &analysis.modules {
        for function in &module.functions {
            let FunctionSignature {
                is_async,
                type_parameters,
                parameters,
                return_type,
                effects,
            } = &function.signature;

            if *is_async && !type_parameters.is_empty() {
                diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E0003,
                    "async generic functions are not available before specialized poll lowering",
                    Some(function.name_span.clone()),
                ));
            }

            let mut parameter_types = Vec::with_capacity(parameters.len());
            for parameter in parameters {
                let Some(ty) = parameter.ty else {
                    diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E9001,
                        format!(
                            "function `{}` reached checking without a parameter type",
                            function.name
                        ),
                        Some(parameter.span.clone()),
                    ));
                    return None;
                };
                if analysis.types.task_payload(ty).is_some() || analysis.types.contains_task(ty) {
                    diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E5002,
                        "tasks cannot be function parameters in this slice",
                        Some(parameter.span.clone()),
                    ));
                }
                if *is_async && analysis.types.contains_resource(ty) {
                    diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E5002,
                        "async task payloads cannot contain resources in this slice",
                        Some(parameter.span.clone()),
                    ));
                }
                parameter_types.push(ty);
            }
            let Some(return_type) = return_type else {
                diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E9001,
                    format!(
                        "function `{}` reached checking without a return type",
                        function.name
                    ),
                    Some(function.name_span.clone()),
                ));
                return None;
            };
            if analysis.types.task_payload(*return_type).is_some()
                || analysis.types.contains_task(*return_type)
            {
                diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E5002,
                    "tasks cannot be function return values in this slice",
                    Some(function.name_span.clone()),
                ));
            }
            if *is_async && analysis.types.contains_resource(*return_type) {
                diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E5002,
                    "async task payloads cannot contain resources in this slice",
                    Some(function.name_span.clone()),
                ));
            }
            signatures.insert(
                function.id,
                SignatureInfo {
                    is_async: *is_async,
                    type_parameters: type_parameters.clone(),
                    parameter_types,
                    return_type: *return_type,
                    effects: effects.clone(),
                    name_span: function.name_span.clone(),
                },
            );
        }
    }
    Some(signatures)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ty {
    Known(Type),
    Error,
}

#[allow(non_upper_case_globals)]
impl Ty {
    const Unit: Self = Self::Known(Type::Unit);
    const Bool: Self = Self::Known(Type::Bool);

    const fn from_public(ty: Type) -> Self {
        Self::Known(ty)
    }

    const fn public(self) -> Option<Type> {
        match self {
            Self::Known(ty) => Some(ty),
            Self::Error => None,
        }
    }
}

#[derive(Clone)]
struct LocalState {
    id: LocalId,
    name: String,
    ty: Option<Ty>,
    mutable: bool,
    kind: LocalKind,
    span: Span,
    used: bool,
    ownership: Ownership,
    task: TaskOwnership,
    consumed_reported: bool,
    task_reported: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ownership {
    NotResource,
    Uninitialized,
    Live,
    Consumed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TaskOwnership {
    NotTask,
    Uninitialized,
    Live,
    Consumed,
}

#[derive(Clone, Default)]
struct ScopeFrame {
    locals: Vec<LocalId>,
    ordinary_resources: Vec<LocalId>,
    using_resources: Vec<LocalId>,
    tasks: Vec<LocalId>,
    loop_boundary: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OwnershipSnapshotEntry {
    ownership: Ownership,
    task: TaskOwnership,
    consumed_reported: bool,
    task_reported: bool,
}

#[derive(Debug, Clone, Copy)]
struct Flow {
    falls_through: bool,
    breaks: bool,
}

impl Flow {
    const FALLS_THROUGH: Self = Self {
        falls_through: true,
        breaks: false,
    };

    const TERMINATES: Self = Self {
        falls_through: false,
        breaks: false,
    };
}

struct CheckSpec {
    output_id: FunctionId,
    display_name: String,
    substitutions: BTreeMap<TypeParamId, Type>,
    stack: Vec<InstantiationFrame>,
    request_instances: bool,
    report_unused_effects: bool,
}

struct FunctionChecker<'a, 'd, 'i, 'h> {
    context: &'a CheckContext<'a>,
    types: &'a mut TypeTable,
    function: &'a HirFunction,
    diagnostics: &'d mut DiagnosticSink,
    instantiations: &'i mut Instantiations,
    holes: &'h mut BTreeMap<HoleId, TypedHole>,
    output_id: FunctionId,
    display_name: String,
    instance_stack: Vec<InstantiationFrame>,
    substitutions: BTreeMap<TypeParamId, Type>,
    request_instances: bool,
    report_unused_effects: bool,
    is_async: bool,
    return_type: Ty,
    locals: Vec<Option<LocalState>>,
    declared_effects: BTreeSet<Effect>,
    actual_effects: BTreeSet<Effect>,
    loop_depth: usize,
    scopes: Vec<ScopeFrame>,
}

impl<'a, 'd, 'i, 'h> FunctionChecker<'a, 'd, 'i, 'h> {
    fn new(
        context: &'a CheckContext<'a>,
        types: &'a mut TypeTable,
        function: &'a HirFunction,
        diagnostics: &'d mut DiagnosticSink,
        instantiations: &'i mut Instantiations,
        holes: &'h mut BTreeMap<HoleId, TypedHole>,
        spec: CheckSpec,
    ) -> Self {
        let mut locals = vec![None; function.locals.len()];
        let mut scopes = vec![ScopeFrame::default()];
        for binding in &function.locals {
            let index = binding.id.as_u32() as usize;
            if index >= locals.len() || locals[index].is_some() {
                diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E9001,
                    format!(
                        "function `{}` has a non-contiguous local table",
                        function.name
                    ),
                    Some(binding.span.clone()),
                ));
                continue;
            }
            let ty = binding
                .ty
                .map(|ty| Ty::from_public(types.substitute(ty, &spec.substitutions)));
            let ownership = match ty.and_then(Ty::public) {
                Some(ty) if types.contains_resource(ty) => {
                    if binding.kind == LocalKind::Parameter {
                        Ownership::Live
                    } else {
                        Ownership::Uninitialized
                    }
                }
                _ => Ownership::NotResource,
            };
            let task = match ty.and_then(Ty::public) {
                Some(ty) if types.task_payload(ty).is_some() => {
                    if binding.kind == LocalKind::Parameter {
                        TaskOwnership::Live
                    } else {
                        TaskOwnership::Uninitialized
                    }
                }
                _ => TaskOwnership::NotTask,
            };
            if binding.kind == LocalKind::Parameter && ownership == Ownership::Live {
                scopes[0].ordinary_resources.push(binding.id);
            }
            if binding.kind == LocalKind::Parameter && task == TaskOwnership::Live {
                scopes[0].tasks.push(binding.id);
            }
            if binding.kind == LocalKind::Parameter {
                scopes[0].locals.push(binding.id);
            }
            locals[index] = Some(LocalState {
                id: binding.id,
                name: binding.name.clone(),
                ty,
                mutable: binding.mutable,
                kind: binding.kind,
                span: binding.span.clone(),
                used: false,
                ownership,
                task,
                consumed_reported: false,
                task_reported: false,
            });
        }
        let declared_effects = function.signature.effects.iter().copied().collect();
        let return_type = function
            .signature
            .return_type
            .map(|ty| Ty::from_public(types.substitute(ty, &spec.substitutions)))
            .unwrap_or(Ty::Error);
        Self {
            context,
            types,
            function,
            diagnostics,
            instantiations,
            holes,
            output_id: spec.output_id,
            display_name: spec.display_name,
            instance_stack: spec.stack,
            substitutions: spec.substitutions.clone(),
            request_instances: spec.request_instances,
            report_unused_effects: spec.report_unused_effects,
            is_async: function.signature.is_async,
            return_type,
            locals,
            declared_effects,
            actual_effects: BTreeSet::new(),
            loop_depth: 0,
            scopes,
        }
    }

    fn check(mut self) -> FunctionDraft {
        let body = self.check_block(&self.function.body, true);
        if body.flow.falls_through {
            self.require_discharged_from(
                0,
                &self.function.name_span,
                "before the function returns",
                true,
            );
            self.require_tasks_discharged_from(
                0,
                &self.function.name_span,
                "before the function returns",
            );
        }
        if self.report_unused_effects {
            for effect in self.declared_effects.difference(&self.actual_effects) {
                self.diagnostics.push(Diagnostic::new(
                    DiagnosticCode::E3001,
                    Severity::Warning,
                    format!(
                        "function `{}` declares effect `{}` but no reachable operation requires it",
                        self.function.name,
                        effect.name()
                    ),
                    Some(self.function.name_span.clone()),
                ));
            }
        }
        let return_type = self.return_type;
        if return_type != Ty::Unit && body.flow.falls_through {
            let return_name = return_type
                .public()
                .map(|ty| self.types.name(ty))
                .unwrap_or_else(|| "<error>".to_owned());
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2012,
                format!(
                    "function `{}` can reach its end without returning `{}`",
                    self.function.name, return_name
                ),
                Some(self.function.name_span.clone()),
            ));
        }

        let mut locals = Vec::with_capacity(self.locals.len());
        for local in &self.locals {
            let Some(local) = local else {
                continue;
            };
            if !local.used && !local.name.starts_with('_') {
                self.diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E2013,
                    format!("local `{}` is never read", local.name),
                    Some(local.span.clone()),
                ));
            }
            locals.push(CheckedLocalDraft {
                id: local.id,
                name: local.name.clone(),
                ty: local.ty.unwrap_or(Ty::Error),
                mutable: local.mutable,
                kind: local.kind,
                span: local.span.clone(),
                used: local.used,
            });
        }

        FunctionDraft {
            id: self.output_id,
            name: self.display_name,
            visibility: self.function.visibility,
            is_async: self.is_async,
            return_type,
            effects: self.function.signature.effects.clone(),
            actual_effects: self.actual_effects.into_iter().collect(),
            locals,
            body: body.block,
            span: self.function.span.clone(),
            name_span: self.function.name_span.clone(),
        }
    }

    fn check_block(&mut self, block: &HirBlock, reachable: bool) -> BlockDraftResult {
        self.check_block_scoped(block, reachable, false)
    }

    fn check_block_scoped(
        &mut self,
        block: &HirBlock,
        reachable: bool,
        loop_boundary: bool,
    ) -> BlockDraftResult {
        self.scopes.push(ScopeFrame {
            loop_boundary,
            ..ScopeFrame::default()
        });
        let mut statements = Vec::with_capacity(block.statements.len());
        let mut can_continue = reachable;
        let mut breaks = false;
        for statement in &block.statements {
            let statement_reachable = reachable && can_continue;
            if reachable && !can_continue {
                self.diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E2015,
                    "statement is unreachable",
                    Some(statement_span(statement).clone()),
                ));
            }
            let flow = self.check_statement(statement, statement_reachable);
            if reachable {
                can_continue = statement_reachable && flow.flow.falls_through;
                if statement_reachable {
                    breaks |= flow.flow.breaks;
                }
            }
            statements.push(flow.statement);
        }
        let falls_through = reachable && can_continue;
        let scope = self.scopes.len().saturating_sub(1);
        if falls_through {
            self.require_scope_discharged(scope, &block.span);
            self.require_scope_tasks_discharged(scope, &block.span);
        }
        self.close_scope(scope);
        self.scopes.pop();
        BlockDraftResult {
            block: BlockDraft {
                statements,
                span: block.span.clone(),
            },
            flow: Flow {
                falls_through,
                breaks,
            },
        }
    }

    fn check_statement(&mut self, statement: &HirStmt, reachable: bool) -> StatementResult {
        match statement {
            HirStmt::Using {
                local,
                name,
                value,
                span,
            } => {
                let value = self.check_expression(value, reachable);
                let ty = value.ty;
                let direct_resource = ty
                    .public()
                    .is_some_and(|ty| self.types.is_direct_resource(ty));
                let closable = ty
                    .public()
                    .is_some_and(|ty| self.types.is_closable_resource(ty));
                if let Some(ty) = ty.public() {
                    if !direct_resource {
                        self.diagnostics.push(Diagnostic::error(
                            DiagnosticCode::E4003,
                            format!(
                                "`using` requires a direct affine resource, found `{}`",
                                self.types.name(ty)
                            ),
                            Some(value.span.clone()),
                        ));
                    } else if !closable {
                        self.diagnostics.push(Diagnostic::error(
                            DiagnosticCode::E4003,
                            format!(
                                "`using` requires a resource with a close path; `{}` is not closable in this slice",
                                self.types.name(ty)
                            ),
                            Some(value.span.clone()),
                        ));
                    }
                }
                self.move_expression(&value, reachable);
                match (*local, closable) {
                    (Some(local), true) => {
                        if let Some(state) = self.local_mut(local) {
                            state.ty = Some(ty);
                            state.mutable = false;
                            state.ownership = Ownership::Live;
                            state.consumed_reported = false;
                        }
                        self.register_scope_resource(local, true);
                        self.register_scope_local(local);
                    }
                    (Some(local), false) => {
                        if let Some(state) = self.local_mut(local) {
                            state.ty = Some(ty);
                            state.mutable = false;
                        }
                    }
                    (None, _) => {
                        self.diagnostics.push(Diagnostic::error(
                            DiagnosticCode::E4003,
                            "`using` must bind the acquired resource to a name",
                            Some(span.clone()),
                        ));
                    }
                }
                let statement = StmtDraft::Using {
                    local: *local,
                    name: name.clone(),
                    ty,
                    value,
                    span: span.clone(),
                };
                StatementResult {
                    statement,
                    flow: Flow::FALLS_THROUGH,
                }
            }
            HirStmt::Let {
                local,
                name,
                mutable,
                annotation,
                value,
                span,
            } => {
                let annotated = annotation.map(Ty::from_public);
                let value = self.check_expression_expected(value, reachable, annotated);
                if let Some(annotation) = annotated {
                    self.expect_type(value.ty, annotation, &value.span, "`let` initializer");
                }
                let ty = annotated.unwrap_or(value.ty);
                let resource = ty
                    .public()
                    .is_some_and(|ty| self.types.contains_resource(ty));
                let task = ty
                    .public()
                    .is_some_and(|ty| self.types.task_payload(ty).is_some());
                let result = ty
                    .public()
                    .is_some_and(|ty| matches!(self.types.kind(ty), TypeKind::Result(_, _)));
                self.move_expression(&value, reachable);
                if let Some(local) = local
                    && let Some(state) = self.local_mut(*local)
                {
                    state.ty = Some(ty);
                    state.mutable = *mutable;
                    state.ownership = if resource {
                        Ownership::Live
                    } else {
                        Ownership::NotResource
                    };
                    state.task = if task {
                        TaskOwnership::Live
                    } else {
                        TaskOwnership::NotTask
                    };
                    state.consumed_reported = false;
                    state.task_reported = false;
                    if resource {
                        self.register_scope_resource(*local, false);
                    }
                    if task {
                        self.register_scope_task(*local);
                    }
                    self.register_scope_local(*local);
                }
                if local.is_none() && resource {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E4003,
                        "resource-bearing values cannot be discarded with `_`",
                        Some(value.span.clone()),
                    ));
                }
                if local.is_none() && task {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E5002,
                        "a task cannot be discarded with `_`",
                        Some(value.span.clone()),
                    ));
                }
                if local.is_none() && result {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2014,
                        "a Result value cannot be discarded with `_`",
                        Some(value.span.clone()),
                    ));
                }
                let statement = StmtDraft::Let {
                    local: *local,
                    name: name.clone(),
                    mutable: *mutable,
                    ty,
                    value,
                    span: span.clone(),
                };
                StatementResult {
                    statement,
                    flow: Flow::FALLS_THROUGH,
                }
            }
            HirStmt::Assign {
                target,
                target_span,
                value,
                span,
            } => {
                let (local, ty) = match target {
                    ValueRef::Local(local) => {
                        let state = self.local(*local).cloned();
                        match state {
                            Some(state) => {
                                if !state.mutable {
                                    self.diagnostics.push(Diagnostic::error(
                                        DiagnosticCode::E2008,
                                        format!(
                                            "cannot assign to immutable local `{}`",
                                            state.name
                                        ),
                                        Some(target_span.clone()),
                                    ));
                                }
                                (Some(*local), state.ty.unwrap_or(Ty::Error))
                            }
                            None => {
                                self.internal_error(
                                    "assignment target has no local binding",
                                    target_span,
                                );
                                (None, Ty::Error)
                            }
                        }
                    }
                    ValueRef::Function(_) | ValueRef::Builtin(_) | ValueRef::Constructor(_) => {
                        self.diagnostics.push(Diagnostic::error(
                            DiagnosticCode::E2008,
                            "assignment target is not a mutable local",
                            Some(target_span.clone()),
                        ));
                        (None, Ty::Error)
                    }
                };
                let value = self.check_expression_expected(value, reachable, Some(ty));
                self.expect_type(value.ty, ty, &value.span, "assignment value");
                let resource = ty
                    .public()
                    .is_some_and(|ty| self.types.contains_resource(ty));
                let task = ty
                    .public()
                    .is_some_and(|ty| self.types.task_payload(ty).is_some());
                if task {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E5002,
                        "task bindings cannot be reassigned",
                        Some(target_span.clone()),
                    ));
                }
                self.move_expression(&value, reachable);
                if let Some(local) = local {
                    let name = self
                        .local(local)
                        .map(|state| state.name.clone())
                        .unwrap_or_else(|| format!("<local {}>", local.as_u32()));
                    let previous = self.local(local).map(|state| state.ownership);
                    if resource && previous == Some(Ownership::Live) {
                        let mut diagnostic = Diagnostic::error(
                            DiagnosticCode::E4002,
                            format!("assignment would overwrite the live affine resource `{name}`"),
                            Some(target_span.clone()),
                        );
                        if let Some(state) = self.local(local) {
                            diagnostic.related.push(RelatedDiagnostic {
                                span: state.span.clone(),
                                message: "resource is still live here".to_owned(),
                            });
                        }
                        self.diagnostics.push(diagnostic);
                    }
                    if let Some(state) = self.local_mut(local) {
                        state.ownership = if resource {
                            Ownership::Live
                        } else {
                            Ownership::NotResource
                        };
                        state.consumed_reported = false;
                    }
                }
                let statement = StmtDraft::Assign {
                    target: local,
                    target_span: target_span.clone(),
                    value,
                    span: span.clone(),
                };
                StatementResult {
                    statement,
                    flow: Flow::FALLS_THROUGH,
                }
            }
            HirStmt::Return { value, span } => {
                let expected = self.return_type();
                let checked = value
                    .as_ref()
                    .map(|value| self.check_expression_expected(value, reachable, Some(expected)));
                match &checked {
                    Some(value) => {
                        self.expect_type(value.ty, expected, &value.span, "return value")
                    }
                    None if expected != Ty::Unit => {
                        if let Some(expected) = expected.public() {
                            self.type_mismatch_at(
                                Type::Unit,
                                expected,
                                span.clone(),
                                "`return` without a value in a non-Unit function",
                            );
                        }
                    }
                    None => {}
                }
                if let Some(value) = &checked {
                    self.move_expression(value, reachable);
                }
                if reachable {
                    self.require_discharged_from(0, span, "before return", true);
                    self.require_tasks_discharged_from(0, span, "before return");
                }
                StatementResult {
                    statement: StmtDraft::Return {
                        value: checked,
                        span: span.clone(),
                    },
                    flow: Flow::TERMINATES,
                }
            }
            HirStmt::If {
                condition,
                then_block,
                else_branch,
                span,
            } => self.check_if(condition, then_block, else_branch.as_ref(), span, reachable),
            HirStmt::While {
                condition,
                body,
                span,
            } => self.check_while(condition, body, span, reachable),
            HirStmt::ForEach {
                local,
                iterable,
                integer_range,
                body,
                span,
                ..
            } => self.check_for_each(*local, iterable, *integer_range, body, span, reachable),
            HirStmt::Break { span } => {
                if self.loop_depth == 0 {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2016,
                        "`break` is only valid inside a loop",
                        Some(span.clone()),
                    ));
                } else if reachable {
                    let boundary = self
                        .scopes
                        .iter()
                        .rposition(|scope| scope.loop_boundary)
                        .unwrap_or(0);
                    self.require_discharged_from(boundary, span, "before `break`", false);
                    self.require_tasks_discharged_from(boundary, span, "before `break`");
                }
                StatementResult {
                    statement: StmtDraft::Break { span: span.clone() },
                    flow: Flow {
                        falls_through: false,
                        breaks: self.loop_depth > 0,
                    },
                }
            }
            HirStmt::Continue { span } => {
                if self.loop_depth == 0 {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2016,
                        "`continue` is only valid inside a loop",
                        Some(span.clone()),
                    ));
                } else if reachable {
                    let boundary = self
                        .scopes
                        .iter()
                        .rposition(|scope| scope.loop_boundary)
                        .unwrap_or(0);
                    self.require_discharged_from(boundary, span, "before `continue`", false);
                    self.require_tasks_discharged_from(boundary, span, "before `continue`");
                }
                StatementResult {
                    statement: StmtDraft::Continue { span: span.clone() },
                    flow: Flow::TERMINATES,
                }
            }
            HirStmt::Expr { expr, span } => {
                let expr = self.check_expression(expr, reachable);
                let discarded_task = expr
                    .ty
                    .public()
                    .is_some_and(|ty| self.types.task_payload(ty).is_some());
                if reachable
                    && !(matches!(&expr.kind, ExprKindDraft::Call { .. }) && expr.ty == Ty::Unit)
                    && !discarded_task
                {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2014,
                        "expression statement must be a call returning Unit",
                        Some(expr.span.clone()),
                    ));
                }
                if reachable && discarded_task {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E5002,
                        "task result must be awaited",
                        Some(expr.span.clone()),
                    ));
                }
                StatementResult {
                    statement: StmtDraft::Expr {
                        expr,
                        span: span.clone(),
                    },
                    flow: Flow::FALLS_THROUGH,
                }
            }
            HirStmt::Invalid { span } => {
                self.internal_error("invalid HIR statement reached type checking", span);
                StatementResult {
                    statement: StmtDraft::Invalid { span: span.clone() },
                    flow: Flow::FALLS_THROUGH,
                }
            }
        }
    }

    fn check_if(
        &mut self,
        condition: &HirExpr,
        then_block: &HirBlock,
        else_branch: Option<&scatto_hir::ElseBranch>,
        span: &Span,
        reachable: bool,
    ) -> StatementResult {
        let constant = constant_bool(condition);
        let checked_condition =
            self.check_expression_expected(condition, reachable, Some(Ty::Bool));
        self.expect_condition(checked_condition.ty, &checked_condition.span, "`if`");
        let then_reachable = reachable && constant != Some(false);
        if reachable && constant == Some(false) {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2015,
                "branch is unreachable because the condition is always false",
                Some(then_block.span.clone()),
            ));
        }
        let base_ownership = self.ownership_snapshot();
        let then_result = self.check_block(then_block, then_reachable);
        let then_ownership = self.ownership_snapshot();
        self.restore_ownership(&base_ownership);
        let else_result = else_branch.map(|branch| {
            let branch_reachable = reachable && constant != Some(true);
            match branch {
                scatto_hir::ElseBranch::Block(block) => {
                    if reachable && constant == Some(true) {
                        self.diagnostics.push(Diagnostic::error(
                            DiagnosticCode::E2015,
                            "branch is unreachable because the condition is always true",
                            Some(block.span.clone()),
                        ));
                    }
                    let result = self.check_block(block, branch_reachable);
                    (ElseDraft::Block(result.block), result.flow)
                }
                scatto_hir::ElseBranch::If(statement) => {
                    if reachable && constant == Some(true) {
                        self.diagnostics.push(Diagnostic::error(
                            DiagnosticCode::E2015,
                            "branch is unreachable because the condition is always true",
                            Some(statement_span(statement).clone()),
                        ));
                    }
                    let result = self.check_statement(statement, branch_reachable);
                    (ElseDraft::If(Box::new(result.statement)), result.flow)
                }
            }
        });
        let else_ownership = self.ownership_snapshot();
        let (else_branch, else_flow) = match else_result {
            Some((branch, flow)) => (Some(branch), flow),
            None => (None, Flow::FALLS_THROUGH),
        };
        self.restore_ownership(&base_ownership);
        if reachable {
            let mut continuing = Vec::new();
            match constant {
                Some(true) => {
                    if then_result.flow.falls_through {
                        continuing.push(then_ownership);
                    }
                }
                Some(false) => {
                    if else_flow.falls_through {
                        continuing.push(else_ownership);
                    }
                }
                None => {
                    if then_result.flow.falls_through {
                        continuing.push(then_ownership);
                    }
                    if else_flow.falls_through {
                        continuing.push(else_ownership);
                    }
                }
            }
            self.merge_ownership(&base_ownership, &continuing, span, "conditional branch");
        }
        let selected_flow = match constant {
            Some(true) => then_result.flow,
            Some(false) => else_flow,
            None => Flow {
                falls_through: then_result.flow.falls_through || else_flow.falls_through,
                breaks: then_result.flow.breaks || else_flow.breaks,
            },
        };
        StatementResult {
            statement: StmtDraft::If {
                condition: checked_condition,
                then_block: then_result.block,
                else_branch,
                span: span.clone(),
            },
            flow: Flow {
                falls_through: reachable && selected_flow.falls_through,
                breaks: reachable && selected_flow.breaks,
            },
        }
    }

    fn check_while(
        &mut self,
        condition: &HirExpr,
        body: &HirBlock,
        span: &Span,
        reachable: bool,
    ) -> StatementResult {
        let constant = constant_bool(condition);
        if reachable && self.is_async {
            self.reject_ordinary_resources_at_async_loop_header(span);
        }
        let condition_base = self.ownership_snapshot();
        let condition = self.check_expression_expected(condition, reachable, Some(Ty::Bool));
        self.expect_condition(condition.ty, &condition.span, "`while`");
        if reachable {
            self.reject_loop_ownership_changes(
                &condition_base,
                span,
                "a loop condition cannot change resource ownership",
            );
        } else {
            self.restore_ownership(&condition_base);
        }
        if reachable && constant == Some(false) {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2015,
                "loop body is unreachable because the condition is always false",
                Some(body.span.clone()),
            ));
        }
        self.loop_depth += 1;
        let body_base = self.ownership_snapshot();
        let body_result = self.check_block_scoped(body, reachable && constant != Some(false), true);
        self.loop_depth -= 1;
        if reachable {
            self.reject_loop_ownership_changes(
                &body_base,
                span,
                "a loop body cannot change resource ownership across iterations",
            );
        } else {
            self.restore_ownership(&body_base);
        }
        let falls_through = if !reachable {
            false
        } else if constant == Some(true) {
            body_result.flow.breaks
        } else {
            true
        };
        StatementResult {
            statement: StmtDraft::While {
                condition,
                body: body_result.block,
                can_fall_through: falls_through,
                span: span.clone(),
            },
            flow: Flow {
                falls_through,
                breaks: false,
            },
        }
    }

    fn check_for_each(
        &mut self,
        local: Option<LocalId>,
        iterable: &HirExpr,
        integer_range: bool,
        body: &HirBlock,
        span: &Span,
        reachable: bool,
    ) -> StatementResult {
        let iterable = if integer_range {
            let bounds = self.types.tuple(vec![Type::Int, Type::Int]);
            self.check_expression_expected(iterable, reachable, Some(Ty::Known(bounds)))
        } else {
            self.check_expression(iterable, reachable)
        };
        let element = match iterable.ty.public().map(|ty| self.types.kind(ty).clone()) {
            Some(TypeKind::Tuple(_)) if integer_range => Some(Type::Int),
            Some(TypeKind::Array(element)) => {
                self.types.option(element);
                Some(element)
            }
            Some(TypeKind::Map(key, value)) => {
                self.check_hash_key(key, &iterable.span);
                Some(self.types.tuple(vec![key, value]))
            }
            Some(actual) if !matches!(actual, TypeKind::Error) => {
                let actual = iterable.ty.public().unwrap_or(Type::Error);
                let expected = self.types.array(Type::Error);
                self.type_mismatch_at(actual, expected, iterable.span.clone(), "`for` iterable");
                None
            }
            _ => None,
        };

        if element.is_none()
            && let Some(local) = local
            && let Some(state) = self.local_mut(local)
        {
            state.used = true;
        }

        let mut checked_body = None;
        let mut can_advance = false;
        let base_ownership = self.ownership_snapshot();
        if let (Some(local), Some(element)) = (local, element) {
            let contains_resource = self.types.contains_resource(element);
            let contains_task = self.types.contains_task(element);
            if contains_resource || contains_task {
                self.diagnostics.push(Diagnostic::error(
                    if contains_task {
                        DiagnosticCode::E5002
                    } else {
                        DiagnosticCode::E4003
                    },
                    "`for` cannot duplicate affine resources or tasks from a collection",
                    Some(iterable.span.clone()),
                ));
            }
            if reachable && self.is_async {
                self.reject_ordinary_resources_at_async_loop_header(span);
            }

            if let Some(state) = self.local_mut(local) {
                state.ty = Some(Ty::Known(element));
                state.mutable = false;
                state.ownership = Ownership::NotResource;
                state.task = TaskOwnership::NotTask;
            }
            self.scopes.push(ScopeFrame {
                loop_boundary: true,
                ..ScopeFrame::default()
            });
            self.register_scope_local(local);
            self.loop_depth += 1;
            let body_result = self.check_block_scoped(body, reachable, true);
            self.loop_depth -= 1;
            can_advance = body_result.flow.falls_through || hir_block_contains_continue(body);
            checked_body = Some(body_result.block);
            self.close_scope(self.scopes.len() - 1);
            self.scopes.pop();
            if reachable {
                self.reject_loop_ownership_changes(
                    &base_ownership,
                    span,
                    "a loop body cannot change resource ownership across iterations",
                );
            } else {
                self.restore_ownership(&base_ownership);
            }
        }

        let statement = match (local, element, checked_body) {
            (Some(local), Some(element), Some(body)) => StmtDraft::ForEach {
                local,
                iterable,
                integer_range,
                element,
                can_advance,
                body,
                span: span.clone(),
            },
            _ => StmtDraft::Invalid { span: span.clone() },
        };
        StatementResult {
            statement,
            flow: Flow {
                falls_through: reachable,
                breaks: false,
            },
        }
    }

    fn check_expression(&mut self, expression: &HirExpr, reachable: bool) -> ExprDraft {
        self.check_expression_expected(expression, reachable, None)
    }

    fn check_expression_expected(
        &mut self,
        expression: &HirExpr,
        reachable: bool,
        expected: Option<Ty>,
    ) -> ExprDraft {
        let span = expression.span.clone();
        let kind = match &expression.kind {
            HirExprKind::Unit => ExprKindDraft::Unit,
            HirExprKind::Bool(value) => ExprKindDraft::Bool(*value),
            HirExprKind::Int(text) => self.check_integer_literal(text, expected, &span),
            HirExprKind::Float(text) => self.check_float_literal(text, expected, &span),
            HirExprKind::String(value) => ExprKindDraft::String(value.clone()),
            HirExprKind::Hole { id, name } => self.check_hole(*id, name, expected, &span),
            HirExprKind::Path(ValueRef::Local(local)) => {
                let ty = self.use_local(*local, &span);
                ExprKindDraft::Local(*local, ty)
            }
            HirExprKind::Path(ValueRef::Function(_) | ValueRef::Builtin(_)) => {
                self.diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E0003,
                    "first-class function values are not available in M1",
                    Some(span.clone()),
                ));
                ExprKindDraft::Invalid
            }
            HirExprKind::Path(ValueRef::Constructor(constructor)) => {
                self.check_constructor(*constructor, &[], &[], expected, reachable, &span)
            }
            HirExprKind::Group(inner) => ExprKindDraft::Group(Box::new(
                self.check_expression_expected(inner, reachable, expected),
            )),
            HirExprKind::Tuple(elements) => self.check_tuple(elements, expected, reachable, &span),
            HirExprKind::Struct {
                declaration,
                fields,
            } => self.check_struct(
                declaration.as_ref().copied(),
                fields,
                expected,
                reachable,
                &span,
            ),
            HirExprKind::Field { base, field } => self.check_field(base, field, reachable, &span),
            HirExprKind::TupleField { base, index } => {
                self.check_tuple_field(base, *index, reachable, &span)
            }
            HirExprKind::Call {
                target,
                type_arguments,
                arguments,
            } => self.check_call(
                target,
                type_arguments,
                arguments,
                expected,
                reachable,
                &span,
            ),
            HirExprKind::Await(operand) => self.check_await(operand, reachable, &span),
            HirExprKind::Try(operand) => self.check_try(operand, expected, reachable, &span),
            HirExprKind::Match { scrutinee, arms } => {
                self.check_match(scrutinee, arms, expected, reachable, &span)
            }
            HirExprKind::Unary(operator, operand) => {
                self.check_unary(*operator, operand, expected, reachable, &span)
            }
            HirExprKind::Binary(operator, left, right) => {
                self.check_binary_expression(*operator, left, right, expected, reachable, &span)
            }
            HirExprKind::Invalid => {
                self.internal_error("invalid HIR expression reached type checking", &span);
                ExprKindDraft::Invalid
            }
        };
        let ty = self.expression_type(&kind);
        ExprDraft { kind, ty, span }
    }

    fn check_hole(
        &mut self,
        id: HoleId,
        name: &str,
        expected: Option<Ty>,
        span: &Span,
    ) -> ExprKindDraft {
        let expected_type = expected
            .and_then(Ty::public)
            .filter(|ty| *ty != Type::Error);
        let expected_name = expected_type.map(|ty| self.types.name(ty));
        let message = match expected_type {
            Some(_) => format!(
                "typed hole `{name}` requires a value of type `{}`",
                expected_name.as_deref().unwrap_or("<error>")
            ),
            None => format!("typed hole `{name}` has no expected type; add a type annotation"),
        };
        let mut diagnostic = Diagnostic::error(DiagnosticCode::E5001, message, Some(span.clone()));
        if let Some(ty) = &expected_name {
            diagnostic.expected = Some(ty.clone());
        }
        if !self.holes.contains_key(&id) {
            let module_path = self
                .context
                .analysis
                .module(id.module())
                .map_or_else(|| "<unknown>".to_owned(), |module| module.path.to_string());
            let function_id = format!("{module_path}::{}", self.function.name);
            let function = HoleFunction {
                id: function_id,
                name: self.function.name.clone(),
                signature: function_signature_text(self.types, self.function),
                is_async: self.function.signature.is_async,
            };
            let (bindings, moved_bindings) = self.hole_bindings();
            let resource_obligations = self.hole_obligations(true);
            let task_obligations = self.hole_obligations(false);
            let candidates = expected_type
                .map(|ty| self.hole_candidates(ty))
                .unwrap_or_default();
            let effects_allowed = self
                .declared_effects
                .iter()
                .map(|effect| effect.name().to_owned())
                .collect();
            self.diagnostics.push(diagnostic);
            self.holes.insert(
                id,
                TypedHole {
                    id,
                    public_id: format!("{module_path}#{}", id.index()),
                    name: name.to_owned(),
                    expected_type: expected_name,
                    span: span.clone(),
                    function: Some(function),
                    bindings,
                    moved_bindings,
                    effects_allowed,
                    resource_obligations,
                    task_obligations,
                    candidates,
                },
            );
        }
        ExprKindDraft::Hole(expected.unwrap_or(Ty::Error))
    }

    fn hole_bindings(&self) -> (Vec<HoleBinding>, Vec<HoleBinding>) {
        let mut bindings = Vec::new();
        let mut moved = Vec::new();
        for local in self.scoped_locals() {
            let Some(state) = self
                .locals
                .get(local.as_u32() as usize)
                .and_then(Option::as_ref)
            else {
                continue;
            };
            let binding = HoleBinding {
                id: local.as_u32(),
                name: state.name.clone(),
                ty: state
                    .ty
                    .and_then(Ty::public)
                    .map_or_else(|| "<unresolved>".to_owned(), |ty| self.types.name(ty)),
                span: state.span.clone(),
                mutable: state.mutable,
                kind: local_kind_name(state.kind).to_owned(),
                state: local_state_name(self.types, state),
            };
            if binding.state == "moved" {
                moved.push(binding.clone());
            }
            bindings.push(binding);
        }
        (bindings, moved)
    }

    fn hole_obligations(&self, resource: bool) -> Vec<HoleObligation> {
        self.scoped_locals()
            .into_iter()
            .filter_map(|local| {
                let state = self.locals.get(local.as_u32() as usize)?.as_ref()?;
                let live = if resource {
                    state.ownership == Ownership::Live
                } else {
                    state.task == TaskOwnership::Live
                };
                if !live {
                    return None;
                }
                Some(HoleObligation {
                    name: state.name.clone(),
                    ty: state
                        .ty
                        .and_then(Ty::public)
                        .map_or_else(|| "<unresolved>".to_owned(), |ty| self.types.name(ty)),
                    state: local_state_name(self.types, state),
                })
            })
            .collect()
    }

    fn scoped_locals(&self) -> Vec<LocalId> {
        let mut seen = BTreeSet::new();
        self.scopes
            .iter()
            .flat_map(|scope| scope.locals.iter().copied())
            .filter(|local| seen.insert(*local))
            .collect()
    }

    fn hole_candidates(&mut self, expected: Type) -> Vec<HoleCandidate> {
        let current_module = self.function.id.module();
        let mut source_modules = BTreeSet::from([current_module]);
        let mut builtin_modules = BTreeSet::new();
        if let Some(module) = self.context.analysis.module(current_module) {
            for import in &module.imports {
                match import.target {
                    Some(ModuleTarget::Source(id)) => {
                        source_modules.insert(id);
                    }
                    Some(ModuleTarget::Builtin(module)) => {
                        builtin_modules.insert(module);
                    }
                    None => {}
                }
            }
        }

        let mut candidates = Vec::new();
        for module in &self.context.analysis.modules {
            let is_current = module.id == current_module;
            if !is_current && !source_modules.contains(&module.id) {
                continue;
            }
            for function in &module.functions {
                if !is_current && function.visibility != Visibility::Public {
                    continue;
                }
                if function.signature.is_async
                    || !function.signature.type_parameters.is_empty()
                    || function.signature.return_type != Some(expected)
                    || !effects_subset(&function.signature.effects, &self.declared_effects)
                {
                    continue;
                }
                candidates.push(HoleCandidate {
                    id: format!("{}::{}", module.path, function.name),
                    signature: function_signature_text(self.types, function),
                    effects: function
                        .signature
                        .effects
                        .iter()
                        .map(|effect| effect.name().to_owned())
                        .collect(),
                    origin: "function".to_owned(),
                    consumption: "call".to_owned(),
                });
            }
            for declaration in &module.types {
                if (!is_current && declaration.visibility != Visibility::Public)
                    || !declaration.type_parameters.is_empty()
                {
                    continue;
                }
                let Some(nominal) = self.types.nominal_type(declaration.id) else {
                    continue;
                };
                if nominal != expected {
                    continue;
                }
                for variant in &declaration.variants {
                    candidates.push(HoleCandidate {
                        id: format!("{}::{}.{}", module.path, declaration.name, variant.name),
                        signature: constructor_signature_text(self.types, declaration, variant),
                        effects: Vec::new(),
                        origin: "constructor".to_owned(),
                        consumption: "constructor".to_owned(),
                    });
                }
            }
        }
        for builtin in BuiltinFunction::ALL {
            let available = builtin_modules.contains(&builtin.module())
                || (builtin.is_sql_value_codec()
                    && (builtin_modules.contains(&BuiltinModule::StdSql)
                        || builtin_modules.contains(&BuiltinModule::StdSqlite)));
            if !available
                || builtin.return_type() != expected
                || !effects_subset(builtin.effects(), &self.declared_effects)
            {
                continue;
            }
            let module_name = if builtin.is_sql_value_codec()
                && builtin_modules.contains(&BuiltinModule::StdSql)
            {
                BuiltinModule::StdSql.name()
            } else {
                builtin.module().name()
            };
            candidates.push(HoleCandidate {
                id: format!("{module_name}::{}", builtin.name()),
                signature: builtin_signature_text(self.types, *builtin),
                effects: builtin
                    .effects()
                    .iter()
                    .map(|effect| effect.name().to_owned())
                    .collect(),
                origin: "builtin".to_owned(),
                consumption: "call".to_owned(),
            });
        }
        candidates.sort_by(|left, right| left.id.cmp(&right.id));
        candidates
    }

    fn check_integer_literal(
        &mut self,
        text: &str,
        expected: Option<Ty>,
        span: &Span,
    ) -> ExprKindDraft {
        let ty = expected
            .and_then(|expected| expected.public())
            .filter(|ty| self.types.kind(*ty).is_integer())
            .unwrap_or(Type::Int);
        match parse_integer_literal(text, ty, self.types) {
            Some(value) => ExprKindDraft::Int(value, ty),
            None => {
                self.diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E2004,
                    format!(
                        "integer literal `{text}` is outside the range of `{}`",
                        self.types.name(ty)
                    ),
                    Some(span.clone()),
                ));
                ExprKindDraft::Invalid
            }
        }
    }

    fn check_float_literal(
        &mut self,
        text: &str,
        expected: Option<Ty>,
        span: &Span,
    ) -> ExprKindDraft {
        let ty = expected
            .and_then(|expected| expected.public())
            .filter(|ty| self.types.kind(*ty).is_float())
            .unwrap_or(Type::F64);
        let normalized = text.replace('_', "");
        let Some(value) = normalized
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
        else {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2004,
                format!("float literal `{text}` is not finite"),
                Some(span.clone()),
            ));
            return ExprKindDraft::Invalid;
        };
        if matches!(self.types.kind(ty), TypeKind::Float { bits: 32 })
            && !(value as f32).is_finite()
        {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2004,
                format!("float literal `{text}` is outside the range of `F32`"),
                Some(span.clone()),
            ));
            return ExprKindDraft::Invalid;
        }
        ExprKindDraft::Float(value, ty)
    }

    fn start_nominal_inference(
        &mut self,
        declaration: &HirTypeDecl,
        explicit: &[Type],
        expected: Option<Ty>,
        span: &Span,
    ) -> Option<CallInference> {
        if !explicit.is_empty() && explicit.len() != declaration.type_parameters.len() {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2006,
                format!(
                    "type `{}` expects {} type argument(s), found {}",
                    declaration.name,
                    declaration.type_parameters.len(),
                    explicit.len()
                ),
                Some(span.clone()),
            ));
            return None;
        }
        let mut inference = CallInference::new(&declaration.type_parameters);
        if !explicit.is_empty() {
            inference.bind_explicit(&declaration.type_parameters, explicit);
        }
        if let Some(expected) = expected.and_then(Ty::public)
            && let TypeKind::Nominal {
                declaration: expected_declaration,
                arguments,
            } = self.types.kind(expected)
            && *expected_declaration == declaration.id
            && arguments.len() == declaration.type_parameters.len()
        {
            for (parameter, argument) in declaration.type_parameters.iter().zip(arguments) {
                let Some(pattern) = parameter.ty else {
                    continue;
                };
                inference.unify(pattern, *argument, self.types);
            }
        }
        Some(inference)
    }

    fn finish_nominal_inference(
        &mut self,
        declaration: &HirTypeDecl,
        inference: CallInference,
        span: &Span,
    ) -> Option<Type> {
        let missing = declaration
            .type_parameters
            .iter()
            .filter(|parameter| !inference.substitutions.contains_key(&parameter.id))
            .map(|parameter| parameter.name.as_str())
            .collect::<Vec<_>>();
        if !missing.is_empty() {
            let names = missing.join(", ");
            let mut diagnostic = Diagnostic::error(
                DiagnosticCode::E2002,
                format!(
                    "type `{}` has unresolved type parameter{}: {names}",
                    declaration.name,
                    if missing.len() == 1 { "" } else { "s" }
                ),
                Some(span.clone()),
            );
            diagnostic.actual = Some(names);
            self.diagnostics.push(diagnostic);
            return None;
        }
        let arguments = declaration
            .type_parameters
            .iter()
            .map(|parameter| inference.substitutions[&parameter.id])
            .collect();
        Some(self.types.nominal(declaration.id, arguments))
    }

    fn nominal_argument_type(&mut self, nominal: Type, member: Type) -> Option<Type> {
        let (declaration, arguments) = match self.types.kind(nominal) {
            TypeKind::Nominal {
                declaration,
                arguments,
            } => (*declaration, arguments.clone()),
            _ => return None,
        };
        let info = self.context.analysis.type_decl(declaration)?;
        if info.type_parameters.len() != arguments.len() {
            return None;
        }
        let mut substitutions = BTreeMap::new();
        for (parameter, argument) in info.type_parameters.iter().zip(arguments) {
            let parameter_type = parameter.ty?;
            let TypeKind::Parameter(parameter_id) = self.types.kind(parameter_type) else {
                return None;
            };
            substitutions.insert(*parameter_id, argument);
        }
        Some(self.types.substitute(member, &substitutions))
    }

    fn check_constructor(
        &mut self,
        constructor: Constructor,
        type_arguments: &[Type],
        arguments: &[HirExpr],
        expected: Option<Ty>,
        reachable: bool,
        span: &Span,
    ) -> ExprKindDraft {
        let expected_type = expected.and_then(Ty::public);
        match constructor {
            Constructor::Nominal {
                declaration,
                variant,
            } => {
                let Some(declaration_info) = self.context.analysis.type_decl(declaration).cloned()
                else {
                    self.internal_error("constructor declaration is missing", span);
                    return ExprKindDraft::Invalid;
                };
                let Some(variant_info) = declaration_info.variants.get(variant as usize).cloned()
                else {
                    self.internal_error("constructor variant is missing", span);
                    return ExprKindDraft::Invalid;
                };
                let Some(mut inference) =
                    self.start_nominal_inference(&declaration_info, type_arguments, expected, span)
                else {
                    return ExprKindDraft::Invalid;
                };
                let mut checked: Vec<Option<ExprDraft>> =
                    arguments.iter().map(|_| None).collect::<Vec<_>>();
                let mut deferred = Vec::new();
                for (index, argument) in arguments.iter().enumerate() {
                    let Some(pattern) = variant_info.payload.get(index).copied() else {
                        checked[index] = Some(self.check_expression(argument, reachable));
                        continue;
                    };
                    let substituted = inference.substitute(self.types, pattern);
                    if expression_is_literal_only(argument)
                        && inference.unresolved(self.types, substituted)
                    {
                        deferred.push(index);
                        continue;
                    }
                    let checked_argument = self.check_expression_expected(
                        argument,
                        reachable,
                        Some(Ty::Known(substituted)),
                    );
                    if let Some(actual) = checked_argument.ty.public() {
                        inference.unify(pattern, actual, self.types);
                    }
                    checked[index] = Some(checked_argument);
                }
                for index in deferred {
                    let Some(pattern) = variant_info.payload.get(index).copied() else {
                        continue;
                    };
                    let substituted = inference.substitute(self.types, pattern);
                    let expected_argument = (!inference.unresolved(self.types, substituted))
                        .then_some(Ty::Known(substituted));
                    let checked_argument = self.check_expression_expected(
                        &arguments[index],
                        reachable,
                        expected_argument,
                    );
                    if let Some(actual) = checked_argument.ty.public() {
                        inference.unify(pattern, actual, self.types);
                    }
                    checked[index] = Some(checked_argument);
                }
                if arguments.len() != variant_info.payload.len() {
                    self.constructor_arity(variant_info.payload.len(), arguments.len(), span);
                }
                let Some(result) =
                    self.finish_nominal_inference(&declaration_info, inference, span)
                else {
                    return ExprKindDraft::Invalid;
                };
                let Some(argument_types) = checked.into_iter().collect::<Option<Vec<_>>>() else {
                    self.internal_error("constructor did not check every payload value", span);
                    return ExprKindDraft::Invalid;
                };
                for (argument, expected_payload) in argument_types
                    .iter()
                    .zip(variant_info.payload.iter().copied())
                {
                    let expected_payload = self
                        .nominal_argument_type(result, expected_payload)
                        .unwrap_or(Type::Error);
                    self.expect_type(
                        argument.ty,
                        Ty::Known(expected_payload),
                        &argument.span,
                        "variant payload",
                    );
                }
                if let Some(expected) = expected
                    && expected
                        .public()
                        .is_some_and(|ty| type_is_concrete(self.types, ty))
                {
                    self.expect_type(Ty::Known(result), expected, span, "constructor result");
                }
                self.finish_constructor(constructor, argument_types, Ty::Known(result))
            }
            Constructor::NumericError(_) => {
                if !arguments.is_empty() {
                    self.constructor_arity(0, arguments.len(), span);
                }
                if !type_arguments.is_empty() {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2006,
                        "NumericError does not accept type arguments",
                        Some(span.clone()),
                    ));
                }
                if let Some(expected) = expected
                    && expected
                        .public()
                        .is_some_and(|ty| type_is_concrete(self.types, ty))
                {
                    self.expect_type(
                        Ty::Known(Type::NumericError),
                        expected,
                        span,
                        "constructor result",
                    );
                }
                self.finish_constructor(constructor, Vec::new(), Ty::Known(Type::NumericError))
            }
            Constructor::TextError(_) => {
                if !arguments.is_empty() {
                    self.constructor_arity(0, arguments.len(), span);
                }
                if !type_arguments.is_empty() {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2006,
                        "TextError does not accept type arguments",
                        Some(span.clone()),
                    ));
                }
                if let Some(expected) = expected
                    && expected
                        .public()
                        .is_some_and(|ty| type_is_concrete(self.types, ty))
                {
                    self.expect_type(
                        Ty::Known(Type::TextError),
                        expected,
                        span,
                        "constructor result",
                    );
                }
                self.finish_constructor(constructor, Vec::new(), Ty::Known(Type::TextError))
            }
            Constructor::CharsetError(_) => {
                if !arguments.is_empty() {
                    self.constructor_arity(0, arguments.len(), span);
                }
                if !type_arguments.is_empty() {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2006,
                        "CharsetError does not accept type arguments",
                        Some(span.clone()),
                    ));
                }
                if let Some(expected) = expected
                    && expected
                        .public()
                        .is_some_and(|ty| type_is_concrete(self.types, ty))
                {
                    self.expect_type(
                        Ty::Known(Type::CharsetError),
                        expected,
                        span,
                        "constructor result",
                    );
                }
                self.finish_constructor(constructor, Vec::new(), Ty::Known(Type::CharsetError))
            }
            Constructor::IndexError(_)
            | Constructor::CollectionError
            | Constructor::ProcessError(_) => {
                let error_type = match constructor {
                    Constructor::CollectionError => Type::CollectionError,
                    Constructor::ProcessError(_) => Type::ProcessError,
                    _ => Type::IndexError,
                };
                if !arguments.is_empty() {
                    self.constructor_arity(0, arguments.len(), span);
                }
                if !type_arguments.is_empty() {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2006,
                        format!(
                            "{} does not accept type arguments",
                            self.types.name(error_type)
                        ),
                        Some(span.clone()),
                    ));
                }
                if let Some(expected) = expected
                    && expected
                        .public()
                        .is_some_and(|ty| type_is_concrete(self.types, ty))
                {
                    self.expect_type(Ty::Known(error_type), expected, span, "constructor result");
                }
                self.finish_constructor(constructor, Vec::new(), Ty::Known(error_type))
            }
            Constructor::FsError(_) => {
                if !arguments.is_empty() {
                    self.constructor_arity(0, arguments.len(), span);
                }
                if !type_arguments.is_empty() {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2006,
                        "FsError does not accept type arguments",
                        Some(span.clone()),
                    ));
                }
                if let Some(expected) = expected
                    && expected
                        .public()
                        .is_some_and(|ty| type_is_concrete(self.types, ty))
                {
                    self.expect_type(
                        Ty::Known(Type::FsError),
                        expected,
                        span,
                        "constructor result",
                    );
                }
                self.finish_constructor(constructor, Vec::new(), Ty::Known(Type::FsError))
            }
            Constructor::EnvError(_) => {
                if !arguments.is_empty() {
                    self.constructor_arity(0, arguments.len(), span);
                }
                if !type_arguments.is_empty() {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2006,
                        "EnvError does not accept type arguments",
                        Some(span.clone()),
                    ));
                }
                if let Some(expected) = expected
                    && expected
                        .public()
                        .is_some_and(|ty| type_is_concrete(self.types, ty))
                {
                    self.expect_type(
                        Ty::Known(Type::EnvError),
                        expected,
                        span,
                        "constructor result",
                    );
                }
                self.finish_constructor(constructor, Vec::new(), Ty::Known(Type::EnvError))
            }
            Constructor::RandomError(_) => {
                if !arguments.is_empty() {
                    self.constructor_arity(0, arguments.len(), span);
                }
                if !type_arguments.is_empty() {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2006,
                        "RandomError does not accept type arguments",
                        Some(span.clone()),
                    ));
                }
                if let Some(expected) = expected
                    && expected
                        .public()
                        .is_some_and(|ty| type_is_concrete(self.types, ty))
                {
                    self.expect_type(
                        Ty::Known(Type::RandomError),
                        expected,
                        span,
                        "constructor result",
                    );
                }
                self.finish_constructor(constructor, Vec::new(), Ty::Known(Type::RandomError))
            }
            Constructor::PathError(_) => {
                if !arguments.is_empty() {
                    self.constructor_arity(0, arguments.len(), span);
                }
                if !type_arguments.is_empty() {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2006,
                        "PathError does not accept type arguments",
                        Some(span.clone()),
                    ));
                }
                if let Some(expected) = expected
                    && expected
                        .public()
                        .is_some_and(|ty| type_is_concrete(self.types, ty))
                {
                    self.expect_type(
                        Ty::Known(Type::PathError),
                        expected,
                        span,
                        "constructor result",
                    );
                }
                self.finish_constructor(constructor, Vec::new(), Ty::Known(Type::PathError))
            }
            Constructor::TaskError(_) => {
                if !arguments.is_empty() {
                    self.constructor_arity(0, arguments.len(), span);
                }
                if !type_arguments.is_empty() {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2006,
                        "TaskError does not accept type arguments",
                        Some(span.clone()),
                    ));
                }
                if let Some(expected) = expected
                    && expected
                        .public()
                        .is_some_and(|ty| type_is_concrete(self.types, ty))
                {
                    self.expect_type(
                        Ty::Known(Type::TaskError),
                        expected,
                        span,
                        "constructor result",
                    );
                }
                self.finish_constructor(constructor, Vec::new(), Ty::Known(Type::TaskError))
            }
            Constructor::HttpError(_) => {
                if !arguments.is_empty() {
                    self.constructor_arity(0, arguments.len(), span);
                }
                if !type_arguments.is_empty() {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2006,
                        "HttpError does not accept type arguments",
                        Some(span.clone()),
                    ));
                }
                if let Some(expected) = expected
                    && expected
                        .public()
                        .is_some_and(|ty| type_is_concrete(self.types, ty))
                {
                    self.expect_type(
                        Ty::Known(Type::HttpError),
                        expected,
                        span,
                        "constructor result",
                    );
                }
                self.finish_constructor(constructor, Vec::new(), Ty::Known(Type::HttpError))
            }
            Constructor::DbError(_) => {
                if !arguments.is_empty() {
                    self.constructor_arity(0, arguments.len(), span);
                }
                if !type_arguments.is_empty() {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2006,
                        "DbError does not accept type arguments",
                        Some(span.clone()),
                    ));
                }
                self.finish_constructor(constructor, Vec::new(), Ty::Known(Type::DbError))
            }
            Constructor::HttpMethod(_) => {
                if !arguments.is_empty() {
                    self.constructor_arity(0, arguments.len(), span);
                }
                if !type_arguments.is_empty() {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2006,
                        "HttpMethod does not accept type arguments",
                        Some(span.clone()),
                    ));
                }
                self.finish_constructor(constructor, Vec::new(), Ty::Known(Type::HttpMethod))
            }
            Constructor::ServerMethod(_) => {
                if !arguments.is_empty() {
                    self.constructor_arity(0, arguments.len(), span);
                }
                if !type_arguments.is_empty() {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2006,
                        "ServerMethod does not accept type arguments",
                        Some(span.clone()),
                    ));
                }
                self.finish_constructor(constructor, Vec::new(), Ty::Known(Type::ServerMethod))
            }
            Constructor::ServerError(_) => {
                if !arguments.is_empty() {
                    self.constructor_arity(0, arguments.len(), span);
                }
                if !type_arguments.is_empty() {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2006,
                        "ServerError does not accept type arguments",
                        Some(span.clone()),
                    ));
                }
                self.finish_constructor(constructor, Vec::new(), Ty::Known(Type::ServerError))
            }
            Constructor::ServerAction(_) => {
                if !type_arguments.is_empty() {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2006,
                        "ServerAction does not accept type arguments",
                        Some(span.clone()),
                    ));
                }
                let argument_types =
                    self.check_arguments(arguments, Some(Type::ServerResponse), reachable);
                if argument_types.len() != 1 {
                    self.constructor_arity(1, argument_types.len(), span);
                    return ExprKindDraft::Invalid;
                }
                self.expect_type(
                    argument_types[0].ty,
                    Ty::Known(Type::ServerResponse),
                    &argument_types[0].span,
                    "ServerAction payload",
                );
                self.finish_constructor(constructor, argument_types, Ty::Known(Type::ServerAction))
            }
            Constructor::JsonError(_) => {
                if !type_arguments.is_empty() {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2006,
                        "JsonError does not accept type arguments",
                        Some(span.clone()),
                    ));
                }
                let argument_types = self.check_arguments(arguments, Some(Type::String), reachable);
                if argument_types.len() != 1 {
                    self.constructor_arity(1, argument_types.len(), span);
                    return ExprKindDraft::Invalid;
                }
                self.expect_type(
                    argument_types[0].ty,
                    Ty::Known(Type::String),
                    &argument_types[0].span,
                    "JsonError path",
                );
                if let Some(expected) = expected
                    && expected
                        .public()
                        .is_some_and(|ty| type_is_concrete(self.types, ty))
                {
                    self.expect_type(
                        Ty::Known(Type::JsonError),
                        expected,
                        span,
                        "constructor result",
                    );
                }
                self.finish_constructor(constructor, argument_types, Ty::Known(Type::JsonError))
            }
            Constructor::TomlError(variant) => {
                if !type_arguments.is_empty() {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2006,
                        "TomlError does not accept type arguments",
                        Some(span.clone()),
                    ));
                }
                let expected_payload = if variant == scatto_hir::TomlErrorVariant::Syntax {
                    Type::Int
                } else {
                    Type::Unit
                };
                let argument_types = if expected_payload == Type::Unit {
                    self.check_arguments(arguments, None, reachable)
                } else {
                    self.check_arguments(arguments, Some(expected_payload), reachable)
                };
                let expected_arity = usize::from(expected_payload != Type::Unit);
                if argument_types.len() != expected_arity {
                    self.constructor_arity(expected_arity, argument_types.len(), span);
                    return ExprKindDraft::Invalid;
                }
                if expected_arity == 1 {
                    self.expect_type(
                        argument_types[0].ty,
                        Ty::Known(Type::Int),
                        &argument_types[0].span,
                        "TomlError.Syntax offset",
                    );
                }
                if let Some(expected) = expected
                    && expected
                        .public()
                        .is_some_and(|ty| type_is_concrete(self.types, ty))
                {
                    self.expect_type(
                        Ty::Known(Type::TomlError),
                        expected,
                        span,
                        "constructor result",
                    );
                }
                self.finish_constructor(constructor, argument_types, Ty::Known(Type::TomlError))
            }
            Constructor::TomlSchemaError(variant) => {
                if !type_arguments.is_empty() {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2006,
                        "TomlSchemaError does not accept type arguments",
                        Some(span.clone()),
                    ));
                }
                let expected_payload = match variant {
                    scatto_hir::TomlSchemaErrorVariant::Syntax => Some(Type::Int),
                    scatto_hir::TomlSchemaErrorVariant::InvalidSchema
                    | scatto_hir::TomlSchemaErrorVariant::Missing
                    | scatto_hir::TomlSchemaErrorVariant::WrongType
                    | scatto_hir::TomlSchemaErrorVariant::UnknownField => Some(Type::String),
                    scatto_hir::TomlSchemaErrorVariant::Limit => None,
                };
                let argument_types = if let Some(payload) = expected_payload {
                    self.check_arguments(arguments, Some(payload), reachable)
                } else {
                    self.check_arguments(arguments, None, reachable)
                };
                let expected_arity = usize::from(expected_payload.is_some());
                if argument_types.len() != expected_arity {
                    self.constructor_arity(expected_arity, argument_types.len(), span);
                    return ExprKindDraft::Invalid;
                }
                if let Some(payload) = expected_payload {
                    self.expect_type(
                        argument_types[0].ty,
                        Ty::Known(payload),
                        &argument_types[0].span,
                        "TomlSchemaError payload",
                    );
                }
                if let Some(expected) = expected
                    && expected
                        .public()
                        .is_some_and(|ty| type_is_concrete(self.types, ty))
                {
                    self.expect_type(
                        Ty::Known(Type::TomlSchemaError),
                        expected,
                        span,
                        "constructor result",
                    );
                }
                self.finish_constructor(
                    constructor,
                    argument_types,
                    Ty::Known(Type::TomlSchemaError),
                )
            }
            Constructor::HtmlError(variant) => {
                if !type_arguments.is_empty() {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2006,
                        "HtmlError does not accept type arguments",
                        Some(span.clone()),
                    ));
                }
                let expected_payload = if variant == scatto_hir::HtmlErrorVariant::InvalidSelector {
                    Type::Int
                } else {
                    Type::Unit
                };
                let argument_types = if expected_payload == Type::Unit {
                    self.check_arguments(arguments, None, reachable)
                } else {
                    self.check_arguments(arguments, Some(expected_payload), reachable)
                };
                let expected_arity = usize::from(expected_payload != Type::Unit);
                if argument_types.len() != expected_arity {
                    self.constructor_arity(expected_arity, argument_types.len(), span);
                    return ExprKindDraft::Invalid;
                }
                if expected_arity == 1 {
                    self.expect_type(
                        argument_types[0].ty,
                        Ty::Known(Type::Int),
                        &argument_types[0].span,
                        "HtmlError.InvalidSelector offset",
                    );
                }
                if let Some(expected) = expected
                    && expected
                        .public()
                        .is_some_and(|ty| type_is_concrete(self.types, ty))
                {
                    self.expect_type(
                        Ty::Known(Type::HtmlError),
                        expected,
                        span,
                        "constructor result",
                    );
                }
                self.finish_constructor(constructor, argument_types, Ty::Known(Type::HtmlError))
            }
            Constructor::CompressError(_) => {
                if !type_arguments.is_empty() {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2006,
                        "CompressError does not accept type arguments",
                        Some(span.clone()),
                    ));
                }
                let argument_types = self.check_arguments(arguments, None, reachable);
                if !argument_types.is_empty() {
                    self.constructor_arity(0, argument_types.len(), span);
                    return ExprKindDraft::Invalid;
                }
                if let Some(expected) = expected
                    && expected
                        .public()
                        .is_some_and(|ty| type_is_concrete(self.types, ty))
                {
                    self.expect_type(
                        Ty::Known(Type::CompressError),
                        expected,
                        span,
                        "constructor result",
                    );
                }
                self.finish_constructor(constructor, argument_types, Ty::Known(Type::CompressError))
            }
            Constructor::RegexError(_) => {
                if !type_arguments.is_empty() {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2006,
                        "RegexError does not accept type arguments",
                        Some(span.clone()),
                    ));
                }
                let argument_types = self.check_arguments(arguments, None, reachable);
                if !argument_types.is_empty() {
                    self.constructor_arity(0, argument_types.len(), span);
                    return ExprKindDraft::Invalid;
                }
                if let Some(expected) = expected
                    && expected
                        .public()
                        .is_some_and(|ty| type_is_concrete(self.types, ty))
                {
                    self.expect_type(
                        Ty::Known(Type::RegexError),
                        expected,
                        span,
                        "constructor result",
                    );
                }
                self.finish_constructor(constructor, argument_types, Ty::Known(Type::RegexError))
            }
            Constructor::OptionSome => {
                if !type_arguments.is_empty() && type_arguments.len() != 1 {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2006,
                        format!(
                            "Option expects 1 type argument, found {}",
                            type_arguments.len()
                        ),
                        Some(span.clone()),
                    ));
                    return ExprKindDraft::Invalid;
                }
                let explicit_payload = type_arguments.first().copied();
                let expected_payload = explicit_payload.or_else(|| {
                    expected_type.and_then(|ty| {
                        if let TypeKind::Option(payload) = self.types.kind(ty) {
                            Some(*payload)
                        } else {
                            None
                        }
                    })
                });
                let argument_types = self.check_arguments(arguments, expected_payload, reachable);
                if argument_types.len() != 1 {
                    self.constructor_arity(1, argument_types.len(), span);
                    return ExprKindDraft::Invalid;
                }
                let payload = expected_payload
                    .or_else(|| argument_types[0].ty.public())
                    .unwrap_or(Type::Error);
                self.expect_type(
                    argument_types[0].ty,
                    Ty::Known(payload),
                    &argument_types[0].span,
                    "variant payload",
                );
                let result = self.types.option(payload);
                if let Some(expected) = expected
                    && expected
                        .public()
                        .is_some_and(|ty| type_is_concrete(self.types, ty))
                {
                    self.expect_type(Ty::Known(result), expected, span, "constructor result");
                }
                self.finish_constructor(constructor, argument_types, Ty::Known(result))
            }
            Constructor::OptionNone => {
                if !arguments.is_empty() {
                    self.constructor_arity(0, arguments.len(), span);
                }
                if !type_arguments.is_empty() && type_arguments.len() != 1 {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2006,
                        format!(
                            "Option expects 1 type argument, found {}",
                            type_arguments.len()
                        ),
                        Some(span.clone()),
                    ));
                    return ExprKindDraft::Invalid;
                }
                let Some(payload) = type_arguments.first().copied().or_else(|| {
                    expected_type.and_then(|ty| {
                        if let TypeKind::Option(payload) = self.types.kind(ty) {
                            Some(*payload)
                        } else {
                            None
                        }
                    })
                }) else {
                    self.ambiguous_constructor(span);
                    return ExprKindDraft::Invalid;
                };
                let result = self.types.option(payload);
                if let Some(expected) = expected
                    && expected
                        .public()
                        .is_some_and(|ty| type_is_concrete(self.types, ty))
                {
                    self.expect_type(Ty::Known(result), expected, span, "constructor result");
                }
                self.finish_constructor(constructor, Vec::new(), Ty::Known(result))
            }
            Constructor::ResultOk | Constructor::ResultErr => {
                if !type_arguments.is_empty() && type_arguments.len() != 2 {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2006,
                        format!(
                            "Result expects 2 type arguments, found {}",
                            type_arguments.len()
                        ),
                        Some(span.clone()),
                    ));
                    return ExprKindDraft::Invalid;
                }
                let explicit_parts = if type_arguments.len() == 2 {
                    Some((type_arguments[0], type_arguments[1]))
                } else {
                    None
                };
                let expected_parts = explicit_parts.or_else(|| {
                    expected_type.and_then(|ty| {
                        if let TypeKind::Result(ok, error) = self.types.kind(ty) {
                            Some((*ok, *error))
                        } else {
                            None
                        }
                    })
                });
                let payload_expected = expected_parts.map(|(ok, error)| {
                    if constructor == Constructor::ResultOk {
                        ok
                    } else {
                        error
                    }
                });
                let argument_types = self.check_arguments(arguments, payload_expected, reachable);
                if argument_types.len() != 1 {
                    self.constructor_arity(1, argument_types.len(), span);
                    return ExprKindDraft::Invalid;
                }
                let Some((ok, error)) = expected_parts else {
                    self.ambiguous_constructor(span);
                    return ExprKindDraft::Invalid;
                };
                let expected_payload = if constructor == Constructor::ResultOk {
                    ok
                } else {
                    error
                };
                self.expect_type(
                    argument_types[0].ty,
                    Ty::Known(expected_payload),
                    &argument_types[0].span,
                    "variant payload",
                );
                let result = self.types.result(ok, error);
                if let Some(expected) = expected
                    && expected
                        .public()
                        .is_some_and(|ty| type_is_concrete(self.types, ty))
                {
                    self.expect_type(Ty::Known(result), expected, span, "constructor result");
                }
                if constructor == Constructor::ResultOk {
                    self.move_expression(&argument_types[0], reachable);
                }
                self.finish_constructor(constructor, argument_types, Ty::Known(result))
            }
        }
    }

    fn constructor_arity(&mut self, expected: usize, actual: usize, span: &Span) {
        let mut diagnostic = Diagnostic::error(
            DiagnosticCode::E2006,
            format!("constructor expects {expected} payload value(s), found {actual}"),
            Some(span.clone()),
        );
        diagnostic.expected = Some(expected.to_string());
        diagnostic.actual = Some(actual.to_string());
        self.diagnostics.push(diagnostic);
    }

    fn ambiguous_constructor(&mut self, span: &Span) {
        self.diagnostics.push(Diagnostic::error(
            DiagnosticCode::E2002,
            "constructor type is ambiguous; add an expected Option/Result type",
            Some(span.clone()),
        ));
    }

    fn check_arguments(
        &mut self,
        arguments: &[HirExpr],
        expected: Option<Type>,
        reachable: bool,
    ) -> Vec<ExprDraft> {
        arguments
            .iter()
            .map(|argument| {
                self.check_expression_expected(argument, reachable, expected.map(Ty::from_public))
            })
            .collect()
    }

    fn finish_constructor(
        &mut self,
        target: Constructor,
        arguments: Vec<ExprDraft>,
        ty: Ty,
    ) -> ExprKindDraft {
        ExprKindDraft::Constructor {
            target,
            arguments,
            ty,
        }
    }

    fn check_tuple(
        &mut self,
        elements: &[HirExpr],
        expected: Option<Ty>,
        reachable: bool,
        span: &Span,
    ) -> ExprKindDraft {
        if elements.len() < 2 {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2001,
                "tuple values require at least two elements",
                Some(span.clone()),
            ));
        } else if elements.len() > 256 {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E0004,
                "tuple value exceeds the 256-element limit",
                Some(span.clone()),
            ));
        }
        let expected_elements =
            expected
                .and_then(Ty::public)
                .and_then(|ty| match self.types.kind(ty) {
                    TypeKind::Tuple(elements) => Some(elements.clone()),
                    _ => None,
                });
        let checked: Vec<ExprDraft> = elements
            .iter()
            .enumerate()
            .map(|(index, element)| {
                self.check_expression_expected(
                    element,
                    reachable,
                    expected_elements
                        .as_ref()
                        .and_then(|elements| elements.get(index))
                        .copied()
                        .map(Ty::from_public),
                )
            })
            .collect();
        if let Some(expected_elements) = &expected_elements {
            if expected_elements.len() != checked.len() {
                self.diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E2001,
                    format!(
                        "tuple type has {} elements, value has {}",
                        expected_elements.len(),
                        checked.len()
                    ),
                    Some(span.clone()),
                ));
            } else {
                for (value, expected_element) in checked.iter().zip(expected_elements) {
                    self.expect_type(
                        value.ty,
                        Ty::Known(*expected_element),
                        &value.span,
                        "tuple element",
                    );
                }
            }
        }
        ExprKindDraft::Tuple(checked)
    }

    fn check_struct(
        &mut self,
        declaration: Option<NominalTypeId>,
        fields: &[scatto_hir::HirFieldInit],
        expected: Option<Ty>,
        reachable: bool,
        span: &Span,
    ) -> ExprKindDraft {
        let Some(declaration) = declaration else {
            return ExprKindDraft::Invalid;
        };
        let Some(info) = self.context.analysis.type_decl(declaration).cloned() else {
            self.internal_error("record declaration is missing", span);
            return ExprKindDraft::Invalid;
        };
        if info.kind != scatto_hir::TypeDeclKind::Struct {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2005,
                format!("`{}` is not a struct", info.name),
                Some(span.clone()),
            ));
            return ExprKindDraft::Invalid;
        }
        let Some(mut inference) = self.start_nominal_inference(&info, &[], expected, span) else {
            return ExprKindDraft::Invalid;
        };
        let mut initialized: Vec<Option<FieldDraft>> =
            (0..info.fields.len()).map(|_| None).collect();
        let mut seen = BTreeSet::new();
        let mut pending = Vec::new();
        let mut deferred = Vec::new();
        for field in fields {
            let Some((index, declaration_field)) = info.field(&field.name) else {
                self.diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E2005,
                    format!("struct `{}` has no field `{}`", info.name, field.name),
                    Some(field.span.clone()),
                ));
                continue;
            };
            if declaration.module() != self.function.id.module()
                && declaration_field.visibility == Visibility::Private
            {
                self.diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E1003,
                    format!("field `{}` is private", field.name),
                    Some(field.span.clone()),
                ));
            }
            if !seen.insert(index) {
                self.diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E1002,
                    format!("duplicate record field `{}`", field.name),
                    Some(field.span.clone()),
                ));
                continue;
            }
            let substituted = inference.substitute(self.types, declaration_field.ty);
            if expression_is_literal_only(&field.value)
                && inference.unresolved(self.types, substituted)
            {
                deferred.push((index, field, declaration_field.ty));
            } else {
                pending.push((index, field, declaration_field.ty, substituted));
            }
        }
        for (index, field, pattern, substituted) in pending {
            let value = self.check_expression_expected(
                &field.value,
                reachable,
                Some(Ty::Known(substituted)),
            );
            if let Some(actual) = value.ty.public() {
                inference.unify(pattern, actual, self.types);
            }
            initialized[index as usize] = Some(FieldDraft {
                name: field.name.clone(),
                index,
                value,
                span: field.span.clone(),
            });
        }
        for (index, field, pattern) in deferred {
            let substituted = inference.substitute(self.types, pattern);
            let expected_value =
                (!inference.unresolved(self.types, substituted)).then_some(Ty::Known(substituted));
            let value = self.check_expression_expected(&field.value, reachable, expected_value);
            if let Some(actual) = value.ty.public() {
                inference.unify(pattern, actual, self.types);
            }
            initialized[index as usize] = Some(FieldDraft {
                name: field.name.clone(),
                index,
                value,
                span: field.span.clone(),
            });
        }
        let Some(ty) = self.finish_nominal_inference(&info, inference, span) else {
            return ExprKindDraft::Invalid;
        };
        let mut complete = Vec::with_capacity(initialized.len());
        for (index, field) in initialized.into_iter().enumerate() {
            match field {
                Some(field) => {
                    let expected_field = self
                        .nominal_argument_type(ty, info.fields[index].ty)
                        .unwrap_or(Type::Error);
                    self.expect_type(
                        field.value.ty,
                        Ty::Known(expected_field),
                        &field.value.span,
                        "record field",
                    );
                    complete.push(field);
                }
                None => self.diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E2005,
                    format!("record is missing field `{}`", info.fields[index].name),
                    Some(span.clone()),
                )),
            }
        }
        if let Some(expected) = expected
            && expected
                .public()
                .is_some_and(|ty| type_is_concrete(self.types, ty))
        {
            self.expect_type(Ty::Known(ty), expected, span, "struct literal");
        }
        ExprKindDraft::Struct {
            declaration,
            fields: complete,
            ty: Ty::Known(ty),
        }
    }

    fn check_field(
        &mut self,
        base: &HirExpr,
        field: &str,
        reachable: bool,
        span: &Span,
    ) -> ExprKindDraft {
        let base = self.check_expression(base, reachable);
        let Some(base_type) = base.ty.public() else {
            return ExprKindDraft::Invalid;
        };
        let Some(declaration) = self.types.declaration(base_type) else {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2005,
                format!(
                    "type `{}` has no field `{field}`",
                    self.types.name(base_type)
                ),
                Some(span.clone()),
            ));
            return ExprKindDraft::Invalid;
        };
        let Some(info) = self.context.analysis.type_decl(declaration).cloned() else {
            self.internal_error("field declaration is missing", span);
            return ExprKindDraft::Invalid;
        };
        if info.kind == scatto_hir::TypeDeclKind::Distinct {
            if field == "value" {
                let Some(value_type) = info.underlying_type else {
                    return ExprKindDraft::Invalid;
                };
                return ExprKindDraft::DistinctValue {
                    base: Box::new(base),
                    ty: Ty::Known(value_type),
                };
            }
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2005,
                format!("distinct type `{}` has no field `{field}`", info.name),
                Some(span.clone()),
            ));
            return ExprKindDraft::Invalid;
        }
        let Some((index, field_info)) = info.field(field) else {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2005,
                format!("struct `{}` has no field `{field}`", info.name),
                Some(span.clone()),
            ));
            return ExprKindDraft::Invalid;
        };
        if declaration.module() != self.function.id.module()
            && field_info.visibility == Visibility::Private
        {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E1003,
                format!("field `{field}` is private"),
                Some(span.clone()),
            ));
        }
        let field_type = self
            .nominal_argument_type(base_type, field_info.ty)
            .unwrap_or(Type::Error);
        ExprKindDraft::Field {
            base: Box::new(base),
            index,
            ty: Ty::Known(field_type),
        }
    }

    fn check_tuple_field(
        &mut self,
        base: &HirExpr,
        index: u32,
        reachable: bool,
        span: &Span,
    ) -> ExprKindDraft {
        let base = self.check_expression(base, reachable);
        let Some(base_type) = base.ty.public() else {
            return ExprKindDraft::Invalid;
        };
        let element = match self.types.kind(base_type) {
            TypeKind::Tuple(elements) => elements.get(index as usize).copied(),
            _ => None,
        };
        let Some(element) = element else {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2005,
                format!("invalid tuple field `. {index}`"),
                Some(span.clone()),
            ));
            return ExprKindDraft::Invalid;
        };
        ExprKindDraft::TupleField {
            base: Box::new(base),
            index,
            ty: Ty::Known(element),
        }
    }

    fn check_await(&mut self, operand: &HirExpr, reachable: bool, span: &Span) -> ExprKindDraft {
        if let HirExprKind::Call {
            target: Some(CallTarget::Builtin(intrinsic)),
            type_arguments,
            arguments,
        } = &operand.kind
        {
            if matches!(
                intrinsic,
                BuiltinFunction::TaskJoin2
                    | BuiltinFunction::TaskTryJoin2
                    | BuiltinFunction::TaskTimeout
            ) {
                return self.check_task_intrinsic_await(
                    *intrinsic,
                    type_arguments,
                    arguments,
                    reachable,
                    span,
                );
            }
            if *intrinsic == BuiltinFunction::TimeSleep {
                return self.check_time_sleep_await(type_arguments, arguments, reachable, span);
            }
            if intrinsic.is_http_task() {
                return self.check_http_intrinsic_await(
                    *intrinsic,
                    type_arguments,
                    arguments,
                    reachable,
                    span,
                );
            }
            if intrinsic.is_http_server_task() {
                return self.check_http_server_intrinsic_await(
                    *intrinsic,
                    type_arguments,
                    arguments,
                    reachable,
                    span,
                );
            }
        }
        let operand = self.check_expression(operand, reachable);
        let payload = operand
            .ty
            .public()
            .and_then(|ty| self.types.task_payload(ty));
        if payload.is_none() {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2001,
                "`await` requires a Task value",
                Some(span.clone()),
            ));
        }
        if !self.is_async {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E5003,
                "`await` is only allowed inside an async function",
                Some(span.clone()),
            ));
        }
        if reachable {
            self.reject_resources_across_await(span);
            self.move_task_expression(&operand, reachable);
            self.check_call_effects(&[Effect::Task], None, reachable, span);
        }
        ExprKindDraft::Await {
            operand: Box::new(operand),
            ty: payload.map_or(Ty::Error, Ty::Known),
        }
    }

    fn check_task_intrinsic_await(
        &mut self,
        intrinsic: BuiltinFunction,
        type_arguments: &[Type],
        arguments: &[HirExpr],
        reachable: bool,
        span: &Span,
    ) -> ExprKindDraft {
        if !type_arguments.is_empty() {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2006,
                format!("{} does not accept type arguments", intrinsic.name()),
                Some(span.clone()),
            ));
            return ExprKindDraft::Invalid;
        }
        let expected_arguments = 2;
        if arguments.len() != expected_arguments {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2006,
                format!(
                    "{} expects {expected_arguments} argument(s), found {}",
                    intrinsic.name(),
                    arguments.len()
                ),
                Some(span.clone()),
            ));
            return ExprKindDraft::Invalid;
        }

        let first = self.check_task_operand(&arguments[0], reachable);
        let second = self.check_expression(&arguments[1], reachable);
        let Some(first_type) = first.ty.public() else {
            return ExprKindDraft::Invalid;
        };
        let Some(second_type) = second.ty.public() else {
            return ExprKindDraft::Invalid;
        };
        let Some(first_payload) = self.types.task_payload(first_type) else {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2001,
                format!("`{}` requires Task arguments", intrinsic.name()),
                Some(first.span.clone()),
            ));
            return ExprKindDraft::Invalid;
        };

        let result_type = if intrinsic == BuiltinFunction::TaskTimeout {
            if second_type != Type::Int {
                self.type_mismatch_at(second_type, Type::Int, second.span.clone(), "timeout value");
                return ExprKindDraft::Invalid;
            }
            self.types.result(first_payload, Type::TaskError)
        } else {
            let Some(second_payload) = self.types.task_payload(second_type) else {
                self.diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E2001,
                    format!("`{}` requires Task arguments", intrinsic.name()),
                    Some(second.span.clone()),
                ));
                return ExprKindDraft::Invalid;
            };
            if intrinsic == BuiltinFunction::TaskTryJoin2 {
                let (first_ok, first_error) = match self.types.kind(first_payload) {
                    TypeKind::Result(ok, error) => (*ok, *error),
                    _ => {
                        self.diagnostics.push(Diagnostic::error(
                            DiagnosticCode::E2001,
                            "try_join2 requires Task<Result<_, E>> arguments",
                            Some(first.span.clone()),
                        ));
                        return ExprKindDraft::Invalid;
                    }
                };
                let (second_ok, second_error) = match self.types.kind(second_payload) {
                    TypeKind::Result(ok, error) => (*ok, *error),
                    _ => {
                        self.diagnostics.push(Diagnostic::error(
                            DiagnosticCode::E2001,
                            "try_join2 requires Task<Result<_, E>> arguments",
                            Some(second.span.clone()),
                        ));
                        return ExprKindDraft::Invalid;
                    }
                };
                if first_error != second_error {
                    self.type_mismatch_at(
                        second_error,
                        first_error,
                        second.span.clone(),
                        "try_join2 error type",
                    );
                    return ExprKindDraft::Invalid;
                }
                let tuple = self.types.tuple(vec![first_ok, second_ok]);
                let inner = self.types.result(tuple, first_error);
                self.types.result(inner, Type::TaskError)
            } else {
                let tuple = self.types.tuple(vec![first_payload, second_payload]);
                self.types.result(tuple, Type::TaskError)
            }
        };

        if !self.is_async {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E5003,
                "`await` is only allowed inside an async function",
                Some(span.clone()),
            ));
        }
        if reachable {
            self.reject_resources_across_await(span);
            self.move_task_expression(&first, reachable);
            self.move_task_expression(&second, reachable);
            self.check_call_effects(&[Effect::Task], None, reachable, span);
        }

        ExprKindDraft::TaskIntrinsic {
            intrinsic,
            arguments: vec![first, second],
            ty: Ty::Known(result_type),
        }
    }

    fn check_time_sleep_await(
        &mut self,
        type_arguments: &[Type],
        arguments: &[HirExpr],
        reachable: bool,
        span: &Span,
    ) -> ExprKindDraft {
        if !type_arguments.is_empty() {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2006,
                "sleep does not accept type arguments",
                Some(span.clone()),
            ));
            return ExprKindDraft::Invalid;
        }
        if arguments.len() != 1 {
            let mut diagnostic = Diagnostic::error(
                DiagnosticCode::E2006,
                format!("sleep expects 1 argument, found {}", arguments.len()),
                Some(span.clone()),
            );
            diagnostic.expected = Some("1".to_owned());
            diagnostic.actual = Some(arguments.len().to_string());
            self.diagnostics.push(diagnostic);
            return ExprKindDraft::Invalid;
        }

        let delay = self.check_expression(&arguments[0], reachable);
        self.expect_type(delay.ty, Ty::Known(Type::Int), &delay.span, "sleep delay");

        if !self.is_async {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E5003,
                "`await` is only allowed inside an async function",
                Some(span.clone()),
            ));
        }
        if reachable {
            self.reject_resources_across_await(span);
            self.check_call_effects(BuiltinFunction::TimeSleep.effects(), None, reachable, span);
        }

        ExprKindDraft::TimeSleep {
            delay: Box::new(delay),
            ty: Ty::Known(self.types.result(Type::Unit, Type::TaskError)),
        }
    }

    fn check_http_intrinsic_await(
        &mut self,
        intrinsic: BuiltinFunction,
        type_arguments: &[Type],
        arguments: &[HirExpr],
        reachable: bool,
        span: &Span,
    ) -> ExprKindDraft {
        let Some(result_type) = intrinsic.http_awaited_result() else {
            self.internal_error(
                "http await handling requires a Task-returning http intrinsic",
                span,
            );
            return ExprKindDraft::Invalid;
        };
        if !self.is_async {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E5003,
                "`await` is only allowed inside an async function",
                Some(span.clone()),
            ));
        }
        // Argument checking runs first so a `Response` consumed by this call is
        // moved before the live-resource-across-await rule runs.
        let call = self.check_http_task_call(intrinsic, type_arguments, arguments, reachable, span);
        if reachable {
            self.reject_resources_across_await(span);
        }
        ExprKindDraft::Await {
            operand: Box::new(call),
            ty: Ty::Known(result_type),
        }
    }

    fn check_task_operand(&mut self, expression: &HirExpr, reachable: bool) -> ExprDraft {
        if let HirExprKind::Call {
            target: Some(CallTarget::Builtin(intrinsic)),
            type_arguments,
            arguments,
        } = &expression.kind
            && intrinsic.is_http_task()
        {
            return self.check_http_task_call(
                *intrinsic,
                type_arguments,
                arguments,
                reachable,
                &expression.span,
            );
        }
        self.check_expression(expression, reachable)
    }

    fn check_http_task_call(
        &mut self,
        intrinsic: BuiltinFunction,
        type_arguments: &[Type],
        arguments: &[HirExpr],
        reachable: bool,
        span: &Span,
    ) -> ExprDraft {
        let Some(result_type) = intrinsic.http_awaited_result() else {
            self.internal_error(
                "http task handling requires a Task-returning intrinsic",
                span,
            );
            return ExprDraft {
                kind: ExprKindDraft::Invalid,
                ty: Ty::Error,
                span: span.clone(),
            };
        };
        if !type_arguments.is_empty() {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2006,
                format!("{} does not accept type arguments", intrinsic.name()),
                Some(span.clone()),
            ));
            return ExprDraft {
                kind: ExprKindDraft::Invalid,
                ty: Ty::Error,
                span: span.clone(),
            };
        }
        let call = self.check_concrete_call(
            CallTarget::Builtin(intrinsic),
            intrinsic.parameter_types(),
            result_type,
            true,
            intrinsic.effects(),
            intrinsic.parameter_modes(),
            None,
            arguments,
            reachable,
            span,
        );
        let task_type = self.types.task(result_type);
        ExprDraft {
            kind: call,
            ty: Ty::Known(task_type),
            span: span.clone(),
        }
    }

    fn check_http_server_run(
        &mut self,
        type_arguments: &[Type],
        arguments: &[HirExpr],
        reachable: bool,
        span: &Span,
    ) -> ExprKindDraft {
        if !type_arguments.is_empty() {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2006,
                "http_server.run does not accept type arguments",
                Some(span.clone()),
            ));
            return ExprKindDraft::Invalid;
        }
        if arguments.len() != 2 {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2006,
                "http_server.run expects a server and a named async handler",
                Some(span.clone()),
            ));
            return ExprKindDraft::Invalid;
        }
        let call = self.check_concrete_call(
            CallTarget::Builtin(BuiltinFunction::HttpServerRun),
            &[Type::Server],
            Type::ServerUnitResult,
            true,
            &[],
            &[ParameterMode::Consume],
            None,
            &arguments[..1],
            reachable,
            span,
        );
        let server = match call {
            ExprKindDraft::Call { arguments, .. } => {
                arguments.into_iter().next().unwrap_or_else(|| ExprDraft {
                    kind: ExprKindDraft::Invalid,
                    ty: Ty::Error,
                    span: span.clone(),
                })
            }
            _ => return ExprKindDraft::Invalid,
        };
        let handler = match &arguments[1].kind {
            HirExprKind::Path(ValueRef::Function(handler)) => *handler,
            _ => {
                self.diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E8005,
                    "http_server.run requires a visible named async function",
                    Some(arguments[1].span.clone()),
                ));
                return ExprKindDraft::Invalid;
            }
        };
        let Some(signature) = self.context.signatures.get(&handler).cloned() else {
            self.internal_error("http_server.run handler has no signature", span);
            return ExprKindDraft::Invalid;
        };
        if !signature.is_async
            || !signature.type_parameters.is_empty()
            || signature.parameter_types != [Type::Int, Type::ServerRequest]
            || signature.return_type != Type::ServerActionResult
        {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2001,
                "http_server.run handler must be `async fn(Int, ServerRequest) -> Result<ServerAction, ServerError>`",
                Some(arguments[1].span.clone()),
            ));
            return ExprKindDraft::Invalid;
        }
        self.check_call_effects(&[Effect::Network, Effect::Task], None, reachable, span);
        self.check_call_effects(
            &signature.effects,
            Some(&signature.name_span),
            reachable,
            span,
        );
        if reachable {
            self.reject_resources_across_await(span);
        }
        let task_type = self.types.task(Type::ServerUnitResult);
        ExprKindDraft::Await {
            operand: Box::new(ExprDraft {
                kind: ExprKindDraft::ServerRun {
                    server: Box::new(server),
                    handler,
                    ty: Ty::Known(task_type),
                },
                ty: Ty::Known(task_type),
                span: span.clone(),
            }),
            ty: Ty::Known(Type::ServerUnitResult),
        }
    }

    fn check_http_server_intrinsic_await(
        &mut self,
        intrinsic: BuiltinFunction,
        type_arguments: &[Type],
        arguments: &[HirExpr],
        reachable: bool,
        span: &Span,
    ) -> ExprKindDraft {
        let Some(result_type) = intrinsic.http_server_awaited_result() else {
            self.internal_error(
                "http_server await handling requires a Task-returning intrinsic",
                span,
            );
            return ExprKindDraft::Invalid;
        };
        if !type_arguments.is_empty() {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2006,
                format!("{} does not accept type arguments", intrinsic.name()),
                Some(span.clone()),
            ));
            return ExprKindDraft::Invalid;
        }
        if !self.is_async {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E5003,
                "`await` is only allowed inside an async function",
                Some(span.clone()),
            ));
        }
        if intrinsic == BuiltinFunction::HttpServerRun {
            return self.check_http_server_run(type_arguments, arguments, reachable, span);
        }
        let call = self.check_concrete_call(
            CallTarget::Builtin(intrinsic),
            intrinsic.parameter_types(),
            result_type,
            true,
            intrinsic.effects(),
            intrinsic.parameter_modes(),
            None,
            arguments,
            reachable,
            span,
        );
        if reachable {
            self.reject_resources_across_await(span);
        }
        let task_type = self.types.task(result_type);
        ExprKindDraft::Await {
            operand: Box::new(ExprDraft {
                kind: call,
                ty: Ty::Known(task_type),
                span: span.clone(),
            }),
            ty: Ty::Known(result_type),
        }
    }

    fn check_try(
        &mut self,
        operand: &HirExpr,
        expected: Option<Ty>,
        reachable: bool,
        span: &Span,
    ) -> ExprKindDraft {
        let operand = self.check_expression(operand, reachable);
        let Some(operand_type) = operand.ty.public() else {
            return ExprKindDraft::Invalid;
        };
        let TypeKind::Result(ok, error) = self.types.kind(operand_type) else {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2001,
                "postfix `?` requires a Result value",
                Some(span.clone()),
            ));
            return ExprKindDraft::Invalid;
        };
        let (ok, error) = (*ok, *error);
        let return_type = self.return_type().public();
        let function_error = return_type.and_then(|ty| {
            if let TypeKind::Result(_, error) = self.types.kind(ty) {
                Some(*error)
            } else {
                None
            }
        });
        if function_error != Some(error) {
            let mut diagnostic = Diagnostic::error(
                DiagnosticCode::E2017,
                "postfix `?` requires the enclosing function to return Result with the same error type",
                Some(span.clone()),
            );
            diagnostic.expected = Some(format!("Result<_, {}>", self.types.name(error)));
            if let Some(function_error) = function_error {
                diagnostic.actual = Some(format!("Result<_, {}>", self.types.name(function_error)));
            }
            self.diagnostics.push(diagnostic);
        }
        if let Some(expected) = expected
            && let Some(expected) = expected.public()
        {
            self.expect_type(Ty::Known(ok), Ty::Known(expected), span, "`?` value");
        }
        if reachable {
            if self.types.contains_resource(operand_type) {
                self.move_expression(&operand, reachable);
            }
            self.require_discharged_from(0, span, "on the `?` error path", true);
        }
        ExprKindDraft::Try {
            operand: Box::new(operand),
            ty: Ty::Known(ok),
        }
    }

    fn check_match(
        &mut self,
        scrutinee: &HirExpr,
        arms: &[HirMatchArm],
        expected: Option<Ty>,
        reachable: bool,
        span: &Span,
    ) -> ExprKindDraft {
        let scrutinee = self.check_expression(scrutinee, reachable);
        let scrutinee_type = scrutinee.ty;
        if reachable
            && scrutinee_type
                .public()
                .is_some_and(|ty| self.types.contains_resource(ty))
        {
            self.move_expression(&scrutinee, reachable);
        }
        let base_ownership = self.ownership_snapshot();
        let mut checked_arms = Vec::with_capacity(arms.len());
        let mut result_type = expected;
        let mut arm_ownership = Vec::with_capacity(arms.len());
        for arm in arms {
            self.restore_ownership(&base_ownership);
            self.scopes.push(ScopeFrame::default());
            let scope = self.scopes.len() - 1;
            let pattern = self.check_pattern(&arm.pattern, scrutinee_type, 0);
            let value = self.check_expression_expected(&arm.value, reachable, result_type);
            if result_type.is_none() {
                result_type = Some(value.ty);
            } else if result_type != Some(value.ty) {
                self.expect_type(
                    value.ty,
                    result_type.unwrap_or(Ty::Error),
                    &value.span,
                    "match arm",
                );
            }
            if value
                .ty
                .public()
                .is_some_and(|ty| self.types.contains_resource(ty))
            {
                self.move_expression(&value, reachable);
            }
            if reachable {
                self.require_scope_discharged(scope, &arm.span);
            }
            arm_ownership.push(self.ownership_snapshot());
            self.close_scope(scope);
            self.scopes.pop();
            checked_arms.push(ArmDraft {
                pattern: pattern.pattern,
                valid: pattern.valid,
                value,
                span: arm.span.clone(),
            });
        }
        self.restore_ownership(&base_ownership);
        if reachable {
            self.merge_ownership(
                &base_ownership,
                &arm_ownership,
                span,
                "match arm resource ownership",
            );
        }
        self.check_match_coverage(scrutinee_type, &checked_arms, span);
        ExprKindDraft::Match {
            scrutinee: Box::new(scrutinee),
            arms: checked_arms,
            ty: result_type.unwrap_or(Ty::Error),
        }
    }

    fn check_pattern(
        &mut self,
        pattern: &HirPattern,
        expected: Ty,
        depth: usize,
    ) -> CheckedPatternDraft {
        let span = pattern.span.clone();
        if depth >= 128 {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E0004,
                "pattern nesting limit reached",
                Some(span.clone()),
            ));
            self.recover_pattern_bindings(pattern, depth);
            return CheckedPatternDraft {
                pattern: wildcard_pattern(&span),
                valid: false,
            };
        }
        let expected_type = expected.public();
        let mut valid = true;
        let kind = match &pattern.kind {
            HirPatternKind::Wildcard => {
                if expected_type.is_some_and(|ty| self.types.contains_resource(ty)) {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E4003,
                        "a resource-bearing payload cannot be discarded by a wildcard pattern",
                        Some(span.clone()),
                    ));
                }
                PatternKindDraft::Wildcard
            }
            HirPatternKind::Binding { local, .. } => {
                let Some(local) = local else {
                    return CheckedPatternDraft {
                        pattern: wildcard_pattern(&span),
                        valid: false,
                    };
                };
                let resource = expected_type.is_some_and(|ty| self.types.contains_resource(ty));
                if let Some(state) = self.local_mut(*local) {
                    state.ty = Some(expected);
                    state.used = true;
                    if resource {
                        state.ownership = Ownership::Live;
                        state.consumed_reported = false;
                    }
                }
                if resource {
                    self.register_scope_resource(*local, false);
                }
                self.register_scope_local(*local);
                PatternKindDraft::Binding(*local)
            }
            HirPatternKind::Bool(value) => {
                if expected != Ty::Bool {
                    self.invalid_pattern(expected, &span);
                    valid = false;
                }
                PatternKindDraft::Bool(*value)
            }
            HirPatternKind::Int(text) => {
                let Some(ty) = expected_type.filter(|ty| self.types.kind(*ty).is_integer()) else {
                    self.invalid_pattern(expected, &span);
                    return CheckedPatternDraft {
                        pattern: wildcard_pattern(&span),
                        valid: false,
                    };
                };
                let Some(value) = parse_integer_literal(text, ty, self.types) else {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2004,
                        format!(
                            "integer pattern `{text}` is outside the range of `{}`",
                            self.types.name(ty)
                        ),
                        Some(span.clone()),
                    ));
                    return CheckedPatternDraft {
                        pattern: wildcard_pattern(&span),
                        valid: false,
                    };
                };
                PatternKindDraft::Int(value)
            }
            HirPatternKind::Tuple(elements) => {
                let expected_elements = expected_type.and_then(|ty| {
                    if let TypeKind::Tuple(elements) = self.types.kind(ty) {
                        Some(elements.clone())
                    } else {
                        None
                    }
                });
                if expected_elements.as_ref().map(Vec::len) != Some(elements.len()) {
                    self.invalid_pattern(expected, &span);
                    self.recover_pattern_bindings(pattern, depth);
                    return CheckedPatternDraft {
                        pattern: wildcard_pattern(&span),
                        valid: false,
                    };
                }
                let mut child_valid = true;
                let elements = elements
                    .iter()
                    .enumerate()
                    .map(|(index, element)| {
                        let checked = self.check_pattern(
                            element,
                            Ty::Known(expected_elements.as_ref().unwrap()[index]),
                            depth + 1,
                        );
                        child_valid &= checked.valid;
                        checked.pattern
                    })
                    .collect();
                valid &= child_valid;
                PatternKindDraft::Tuple(elements)
            }
            HirPatternKind::Constructor { target, payload } => {
                let Some(target) = target else {
                    self.recover_pattern_bindings(pattern, depth);
                    return CheckedPatternDraft {
                        pattern: wildcard_pattern(&span),
                        valid: false,
                    };
                };
                let Some(payload_types) = self.pattern_payload_types(*target, expected, &span)
                else {
                    self.recover_pattern_bindings(pattern, depth);
                    return CheckedPatternDraft {
                        pattern: wildcard_pattern(&span),
                        valid: false,
                    };
                };
                if payload.len() != payload_types.len() {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2018,
                        format!(
                            "pattern expects {} payload value(s), found {}",
                            payload_types.len(),
                            payload.len()
                        ),
                        Some(span.clone()),
                    ));
                    valid = false;
                }
                let mut child_valid = true;
                let payload = payload
                    .iter()
                    .enumerate()
                    .map(|(index, pattern)| {
                        let expected = payload_types
                            .get(index)
                            .copied()
                            .map_or(Ty::Error, Ty::Known);
                        let checked = self.check_pattern(pattern, expected, depth + 1);
                        child_valid &= checked.valid;
                        checked.pattern
                    })
                    .collect();
                valid &= child_valid;
                PatternKindDraft::Constructor {
                    target: *target,
                    payload,
                }
            }
        };
        CheckedPatternDraft {
            pattern: PatternDraft { kind, span },
            valid,
        }
    }

    fn recover_pattern_bindings(&mut self, pattern: &HirPattern, depth: usize) {
        if depth >= 128 {
            return;
        }
        match &pattern.kind {
            HirPatternKind::Binding {
                local: Some(local), ..
            } => {
                if let Some(state) = self.local_mut(*local)
                    && state.ty.is_none()
                {
                    state.ty = Some(Ty::Error);
                }
            }
            HirPatternKind::Tuple(elements) => {
                for element in elements {
                    self.recover_pattern_bindings(element, depth + 1);
                }
            }
            HirPatternKind::Constructor { payload, .. } => {
                for element in payload {
                    self.recover_pattern_bindings(element, depth + 1);
                }
            }
            HirPatternKind::Wildcard
            | HirPatternKind::Binding { local: None, .. }
            | HirPatternKind::Bool(_)
            | HirPatternKind::Int(_) => {}
        }
    }

    fn pattern_payload_types(
        &mut self,
        target: Constructor,
        expected: Ty,
        span: &Span,
    ) -> Option<Vec<Type>> {
        let expected_type = expected.public()?;
        match target {
            Constructor::Nominal {
                declaration,
                variant,
            } => {
                if self.types.declaration(expected_type) != Some(declaration) {
                    self.invalid_pattern(expected, span);
                    return None;
                }
                let info = self.context.analysis.type_decl(declaration)?.clone();
                let variant = info.variants.get(variant as usize)?;
                let nominal = expected_type;
                variant
                    .payload
                    .iter()
                    .copied()
                    .map(|payload| self.nominal_argument_type(nominal, payload))
                    .collect()
            }
            Constructor::NumericError(_) => {
                if matches!(self.types.kind(expected_type), TypeKind::NumericError) {
                    Some(Vec::new())
                } else {
                    self.invalid_pattern(expected, span);
                    None
                }
            }
            Constructor::TextError(_) => {
                if matches!(self.types.kind(expected_type), TypeKind::TextError) {
                    Some(Vec::new())
                } else {
                    self.invalid_pattern(expected, span);
                    None
                }
            }
            Constructor::CharsetError(_) => {
                if matches!(self.types.kind(expected_type), TypeKind::CharsetError) {
                    Some(Vec::new())
                } else {
                    self.invalid_pattern(expected, span);
                    None
                }
            }
            Constructor::IndexError(_) | Constructor::CollectionError => {
                let error_type = match target {
                    Constructor::CollectionError => Type::CollectionError,
                    _ => Type::IndexError,
                };
                if expected_type == error_type {
                    Some(Vec::new())
                } else {
                    self.invalid_pattern(expected, span);
                    None
                }
            }
            Constructor::FsError(_) => {
                if matches!(self.types.kind(expected_type), TypeKind::FsError) {
                    Some(Vec::new())
                } else {
                    self.invalid_pattern(expected, span);
                    None
                }
            }
            Constructor::EnvError(_) => {
                if matches!(self.types.kind(expected_type), TypeKind::EnvError) {
                    Some(Vec::new())
                } else {
                    self.invalid_pattern(expected, span);
                    None
                }
            }
            Constructor::RandomError(_) => {
                if matches!(self.types.kind(expected_type), TypeKind::RandomError) {
                    Some(Vec::new())
                } else {
                    self.invalid_pattern(expected, span);
                    None
                }
            }
            Constructor::PathError(_) => {
                if matches!(self.types.kind(expected_type), TypeKind::PathError) {
                    Some(Vec::new())
                } else {
                    self.invalid_pattern(expected, span);
                    None
                }
            }
            Constructor::TaskError(_) => {
                if matches!(self.types.kind(expected_type), TypeKind::TaskError) {
                    Some(Vec::new())
                } else {
                    self.invalid_pattern(expected, span);
                    None
                }
            }
            Constructor::HttpError(_) => {
                if matches!(
                    self.types.kind(expected_type),
                    TypeKind::Opaque(OpaqueKind::HttpError)
                ) {
                    Some(Vec::new())
                } else {
                    self.invalid_pattern(expected, span);
                    None
                }
            }
            Constructor::DbError(_) => {
                if matches!(
                    self.types.kind(expected_type),
                    TypeKind::Opaque(OpaqueKind::DbError)
                ) {
                    Some(Vec::new())
                } else {
                    self.invalid_pattern(expected, span);
                    None
                }
            }
            Constructor::HttpMethod(_) => {
                if matches!(
                    self.types.kind(expected_type),
                    TypeKind::Opaque(OpaqueKind::HttpMethod)
                ) {
                    Some(Vec::new())
                } else {
                    self.invalid_pattern(expected, span);
                    None
                }
            }
            Constructor::ServerMethod(_) => {
                if matches!(
                    self.types.kind(expected_type),
                    TypeKind::Opaque(OpaqueKind::ServerMethod)
                ) {
                    Some(Vec::new())
                } else {
                    self.invalid_pattern(expected, span);
                    None
                }
            }
            Constructor::ServerError(_) => {
                if matches!(
                    self.types.kind(expected_type),
                    TypeKind::Opaque(OpaqueKind::ServerError)
                ) {
                    Some(Vec::new())
                } else {
                    self.invalid_pattern(expected, span);
                    None
                }
            }
            Constructor::ServerAction(_) => {
                if matches!(
                    self.types.kind(expected_type),
                    TypeKind::Opaque(OpaqueKind::ServerAction)
                ) {
                    Some(vec![Type::ServerResponse])
                } else {
                    self.invalid_pattern(expected, span);
                    None
                }
            }
            Constructor::JsonError(_) => {
                if matches!(self.types.kind(expected_type), TypeKind::JsonError) {
                    Some(vec![Type::String])
                } else {
                    self.invalid_pattern(expected, span);
                    None
                }
            }
            Constructor::TomlError(variant) => {
                if matches!(self.types.kind(expected_type), TypeKind::TomlError) {
                    if variant == scatto_hir::TomlErrorVariant::Syntax {
                        Some(vec![Type::Int])
                    } else {
                        Some(Vec::new())
                    }
                } else {
                    self.invalid_pattern(expected, span);
                    None
                }
            }
            Constructor::TomlSchemaError(variant) => {
                if matches!(self.types.kind(expected_type), TypeKind::TomlSchemaError) {
                    match variant {
                        scatto_hir::TomlSchemaErrorVariant::Syntax => Some(vec![Type::Int]),
                        scatto_hir::TomlSchemaErrorVariant::InvalidSchema
                        | scatto_hir::TomlSchemaErrorVariant::Missing
                        | scatto_hir::TomlSchemaErrorVariant::WrongType
                        | scatto_hir::TomlSchemaErrorVariant::UnknownField => {
                            Some(vec![Type::String])
                        }
                        scatto_hir::TomlSchemaErrorVariant::Limit => Some(Vec::new()),
                    }
                } else {
                    self.invalid_pattern(expected, span);
                    None
                }
            }
            Constructor::HtmlError(variant) => {
                if matches!(self.types.kind(expected_type), TypeKind::HtmlError) {
                    if variant == scatto_hir::HtmlErrorVariant::InvalidSelector {
                        Some(vec![Type::Int])
                    } else {
                        Some(Vec::new())
                    }
                } else {
                    self.invalid_pattern(expected, span);
                    None
                }
            }
            Constructor::CompressError(_) => {
                if matches!(self.types.kind(expected_type), TypeKind::CompressError) {
                    Some(Vec::new())
                } else {
                    self.invalid_pattern(expected, span);
                    None
                }
            }
            Constructor::ProcessError(_) => {
                if expected_type == Type::ProcessError {
                    Some(Vec::new())
                } else {
                    self.invalid_pattern(expected, span);
                    None
                }
            }
            Constructor::RegexError(_) => {
                if matches!(self.types.kind(expected_type), TypeKind::RegexError) {
                    Some(Vec::new())
                } else {
                    self.invalid_pattern(expected, span);
                    None
                }
            }
            Constructor::OptionSome => {
                if let TypeKind::Option(payload) = self.types.kind(expected_type) {
                    Some(vec![*payload])
                } else {
                    self.invalid_pattern(expected, span);
                    None
                }
            }
            Constructor::OptionNone => {
                if matches!(self.types.kind(expected_type), TypeKind::Option(_)) {
                    Some(Vec::new())
                } else {
                    self.invalid_pattern(expected, span);
                    None
                }
            }
            Constructor::ResultOk => {
                if let TypeKind::Result(ok, _) = self.types.kind(expected_type) {
                    Some(vec![*ok])
                } else {
                    self.invalid_pattern(expected, span);
                    None
                }
            }
            Constructor::ResultErr => {
                if let TypeKind::Result(_, error) = self.types.kind(expected_type) {
                    Some(vec![*error])
                } else {
                    self.invalid_pattern(expected, span);
                    None
                }
            }
        }
    }

    fn invalid_pattern(&mut self, expected: Ty, span: &Span) {
        let name = expected
            .public()
            .map(|ty| self.types.name(ty))
            .unwrap_or_else(|| "<error>".to_owned());
        self.diagnostics.push(Diagnostic::error(
            DiagnosticCode::E2018,
            format!("pattern is not valid for type `{name}`"),
            Some(span.clone()),
        ));
    }

    fn check_match_coverage(&mut self, scrutinee: Ty, arms: &[ArmDraft], span: &Span) {
        let Some(scrutinee) = scrutinee.public() else {
            return;
        };
        if arms.iter().any(|arm| !arm.valid) {
            return;
        }
        let mut rows: Vec<Vec<PatternDraft>> = Vec::with_capacity(arms.len());
        for arm in arms {
            if !rows.is_empty() {
                let mut budget = MAX_EXHAUSTIVENESS_STEPS;
                let prefix_exhaustive = match self.rows_exhaustive(&rows, &[scrutinee], &mut budget)
                {
                    Ok(exhaustive) => exhaustive,
                    Err(CoverageLimitExceeded) => {
                        self.diagnostics.push(Diagnostic::error(
                            DiagnosticCode::E0004,
                            "match exhaustiveness matrix exceeds the 4096-step limit",
                            Some(arm.pattern.span.clone()),
                        ));
                        return;
                    }
                };
                let duplicate = rows.iter().any(|row| {
                    row.first()
                        .is_some_and(|prior| pattern_covers(prior, &arm.pattern))
                });
                if prefix_exhaustive || duplicate {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2011,
                        "match arm is unreachable because previous patterns cover it",
                        Some(arm.pattern.span.clone()),
                    ));
                }
            }
            rows.push(vec![arm.pattern.clone()]);
        }
        if !rows.is_empty() {
            let mut budget = MAX_EXHAUSTIVENESS_STEPS;
            match self.rows_exhaustive(&rows, &[scrutinee], &mut budget) {
                Ok(true) => {}
                Ok(false) => self.diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E2010,
                    format!(
                        "match on `{}` is not exhaustive",
                        self.types.name(scrutinee)
                    ),
                    Some(span.clone()),
                )),
                Err(CoverageLimitExceeded) => self.diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E0004,
                    "match exhaustiveness matrix exceeds the 4096-step limit",
                    Some(span.clone()),
                )),
            }
        }
    }

    fn rows_exhaustive(
        &mut self,
        rows: &[Vec<PatternDraft>],
        types: &[Type],
        budget: &mut usize,
    ) -> Result<bool, CoverageLimitExceeded> {
        if *budget == 0 {
            return Err(CoverageLimitExceeded);
        }
        *budget -= 1;
        if types.is_empty() {
            return Ok(!rows.is_empty());
        }
        let first_type = types[0];
        let rest = &types[1..];
        match self.types.kind(first_type) {
            TypeKind::Unit
            | TypeKind::Integer { .. }
            | TypeKind::Float { .. }
            | TypeKind::String
            | TypeKind::Bytes
            | TypeKind::JsonValue
            | TypeKind::HtmlDocument
            | TypeKind::HtmlNode
            | TypeKind::RegexPattern
            | TypeKind::Array(_)
            | TypeKind::Map(_, _)
            | TypeKind::Parameter(_)
            | TypeKind::Task(_)
            | TypeKind::Opaque(
                OpaqueKind::RequestOptions
                | OpaqueKind::Header
                | OpaqueKind::SessionOptions
                | OpaqueKind::RefinementError
                | OpaqueKind::ServerOptions
                | OpaqueKind::ServerRoute
                | OpaqueKind::ServerHeader
                | OpaqueKind::ServerResponse
                | OpaqueKind::ServerRequest
                | OpaqueKind::SqlValue
                | OpaqueKind::SqlKind
                | OpaqueKind::TomlDocument,
            )
            | TypeKind::Resource(_) => {
                let expanded = expand_wildcard_rows(rows, rest);
                if expanded.is_empty() {
                    Ok(false)
                } else {
                    self.rows_exhaustive(&expanded, rest, budget)
                }
            }
            TypeKind::Bool => {
                for value in [false, true] {
                    let expanded = expand_constructor_rows(
                        rows,
                        |pattern| match &pattern.kind {
                            PatternKindDraft::Bool(candidate) => *candidate == value,
                            PatternKindDraft::Wildcard | PatternKindDraft::Binding(_) => true,
                            _ => false,
                        },
                        rest,
                    );
                    if expanded.is_empty() {
                        return Ok(false);
                    }
                    if !self.rows_exhaustive(&expanded, rest, budget)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            TypeKind::NumericError => self.constructor_rows_exhaustive(
                rows,
                &[
                    (
                        Constructor::NumericError(scatto_hir::NumericErrorVariant::Overflow),
                        Vec::new(),
                    ),
                    (
                        Constructor::NumericError(scatto_hir::NumericErrorVariant::DivisionByZero),
                        Vec::new(),
                    ),
                    (
                        Constructor::NumericError(scatto_hir::NumericErrorVariant::OutOfRange),
                        Vec::new(),
                    ),
                    (
                        Constructor::NumericError(scatto_hir::NumericErrorVariant::NotIntegral),
                        Vec::new(),
                    ),
                ],
                rest,
                budget,
            ),
            TypeKind::TextError => self.constructor_rows_exhaustive(
                rows,
                &[
                    (
                        Constructor::TextError(scatto_hir::TextErrorVariant::InvalidUtf8),
                        Vec::new(),
                    ),
                    (
                        Constructor::TextError(scatto_hir::TextErrorVariant::InvalidBoundary),
                        Vec::new(),
                    ),
                    (
                        Constructor::TextError(scatto_hir::TextErrorVariant::OutOfRange),
                        Vec::new(),
                    ),
                ],
                rest,
                budget,
            ),
            TypeKind::CharsetError => self.constructor_rows_exhaustive(
                rows,
                &[
                    (
                        Constructor::CharsetError(scatto_hir::CharsetErrorVariant::UnknownEncoding),
                        Vec::new(),
                    ),
                    (
                        Constructor::CharsetError(scatto_hir::CharsetErrorVariant::InvalidSequence),
                        Vec::new(),
                    ),
                    (
                        Constructor::CharsetError(scatto_hir::CharsetErrorVariant::Limit),
                        Vec::new(),
                    ),
                ],
                rest,
                budget,
            ),
            TypeKind::CollectionError => self.constructor_rows_exhaustive(
                rows,
                &[(Constructor::CollectionError, Vec::new())],
                rest,
                budget,
            ),
            TypeKind::IndexError => self.constructor_rows_exhaustive(
                rows,
                &[(
                    Constructor::IndexError(scatto_hir::IndexErrorVariant::OutOfBounds),
                    Vec::new(),
                )],
                rest,
                budget,
            ),
            TypeKind::FsError => self.constructor_rows_exhaustive(
                rows,
                &[
                    (
                        Constructor::FsError(scatto_hir::FsErrorVariant::NotFound),
                        Vec::new(),
                    ),
                    (
                        Constructor::FsError(scatto_hir::FsErrorVariant::Denied),
                        Vec::new(),
                    ),
                    (
                        Constructor::FsError(scatto_hir::FsErrorVariant::Limit),
                        Vec::new(),
                    ),
                    (
                        Constructor::FsError(scatto_hir::FsErrorVariant::InvalidPath),
                        Vec::new(),
                    ),
                    (
                        Constructor::FsError(scatto_hir::FsErrorVariant::Io),
                        Vec::new(),
                    ),
                ],
                rest,
                budget,
            ),
            TypeKind::EnvError => self.constructor_rows_exhaustive(
                rows,
                &[(
                    Constructor::EnvError(scatto_hir::EnvErrorVariant::Denied),
                    Vec::new(),
                )],
                rest,
                budget,
            ),
            TypeKind::RandomError => self.constructor_rows_exhaustive(
                rows,
                &[
                    (
                        Constructor::RandomError(scatto_hir::RandomErrorVariant::Limit),
                        Vec::new(),
                    ),
                    (
                        Constructor::RandomError(scatto_hir::RandomErrorVariant::Unavailable),
                        Vec::new(),
                    ),
                ],
                rest,
                budget,
            ),
            TypeKind::JsonError => self.constructor_rows_exhaustive(
                rows,
                &[
                    (
                        Constructor::JsonError(scatto_hir::JsonErrorVariant::Syntax),
                        vec![Type::String],
                    ),
                    (
                        Constructor::JsonError(scatto_hir::JsonErrorVariant::MissingField),
                        vec![Type::String],
                    ),
                    (
                        Constructor::JsonError(scatto_hir::JsonErrorVariant::WrongType),
                        vec![Type::String],
                    ),
                    (
                        Constructor::JsonError(scatto_hir::JsonErrorVariant::Range),
                        vec![Type::String],
                    ),
                    (
                        Constructor::JsonError(scatto_hir::JsonErrorVariant::Limit),
                        vec![Type::String],
                    ),
                    (
                        Constructor::JsonError(scatto_hir::JsonErrorVariant::DuplicateKey),
                        vec![Type::String],
                    ),
                ],
                rest,
                budget,
            ),
            TypeKind::TomlError => self.constructor_rows_exhaustive(
                rows,
                &scatto_hir::TomlErrorVariant::ALL.map(|variant| {
                    (
                        Constructor::TomlError(variant),
                        if variant == scatto_hir::TomlErrorVariant::Syntax {
                            vec![Type::Int]
                        } else {
                            Vec::new()
                        },
                    )
                }),
                rest,
                budget,
            ),
            TypeKind::TomlSchemaError => self.constructor_rows_exhaustive(
                rows,
                &scatto_hir::TomlSchemaErrorVariant::ALL.map(|variant| {
                    (
                        Constructor::TomlSchemaError(variant),
                        match variant {
                            scatto_hir::TomlSchemaErrorVariant::Syntax => vec![Type::Int],
                            scatto_hir::TomlSchemaErrorVariant::InvalidSchema
                            | scatto_hir::TomlSchemaErrorVariant::Missing
                            | scatto_hir::TomlSchemaErrorVariant::WrongType
                            | scatto_hir::TomlSchemaErrorVariant::UnknownField => {
                                vec![Type::String]
                            }
                            scatto_hir::TomlSchemaErrorVariant::Limit => Vec::new(),
                        },
                    )
                }),
                rest,
                budget,
            ),
            TypeKind::HtmlError => self.constructor_rows_exhaustive(
                rows,
                &scatto_hir::HtmlErrorVariant::ALL.map(|variant| {
                    (
                        Constructor::HtmlError(variant),
                        if variant == scatto_hir::HtmlErrorVariant::InvalidSelector {
                            vec![Type::Int]
                        } else {
                            Vec::new()
                        },
                    )
                }),
                rest,
                budget,
            ),
            TypeKind::RegexError => self.constructor_rows_exhaustive(
                rows,
                &scatto_hir::RegexErrorVariant::ALL
                    .map(|variant| (Constructor::RegexError(variant), Vec::new())),
                rest,
                budget,
            ),
            TypeKind::CompressError => self.constructor_rows_exhaustive(
                rows,
                &scatto_hir::CompressErrorVariant::ALL
                    .map(|variant| (Constructor::CompressError(variant), Vec::new())),
                rest,
                budget,
            ),
            TypeKind::ProcessError => self.constructor_rows_exhaustive(
                rows,
                &scatto_hir::ProcessErrorVariant::ALL
                    .map(|variant| (Constructor::ProcessError(variant), Vec::new())),
                rest,
                budget,
            ),
            TypeKind::PathError => self.constructor_rows_exhaustive(
                rows,
                &[
                    (
                        Constructor::PathError(scatto_hir::PathErrorVariant::Invalid),
                        Vec::new(),
                    ),
                    (
                        Constructor::PathError(scatto_hir::PathErrorVariant::TooLong),
                        Vec::new(),
                    ),
                ],
                rest,
                budget,
            ),
            TypeKind::TaskError => self.constructor_rows_exhaustive(
                rows,
                &[
                    (
                        Constructor::TaskError(scatto_hir::TaskErrorVariant::Cancelled),
                        Vec::new(),
                    ),
                    (
                        Constructor::TaskError(scatto_hir::TaskErrorVariant::Timeout),
                        Vec::new(),
                    ),
                    (
                        Constructor::TaskError(scatto_hir::TaskErrorVariant::InvalidTimeout),
                        Vec::new(),
                    ),
                    (
                        Constructor::TaskError(scatto_hir::TaskErrorVariant::Limit),
                        Vec::new(),
                    ),
                ],
                rest,
                budget,
            ),
            TypeKind::Opaque(OpaqueKind::HttpError) => self.constructor_rows_exhaustive(
                rows,
                &[
                    (
                        Constructor::HttpError(scatto_hir::HttpErrorVariant::InvalidUrl),
                        Vec::new(),
                    ),
                    (
                        Constructor::HttpError(scatto_hir::HttpErrorVariant::Denied),
                        Vec::new(),
                    ),
                    (
                        Constructor::HttpError(scatto_hir::HttpErrorVariant::Dns),
                        Vec::new(),
                    ),
                    (
                        Constructor::HttpError(scatto_hir::HttpErrorVariant::Connect),
                        Vec::new(),
                    ),
                    (
                        Constructor::HttpError(scatto_hir::HttpErrorVariant::Tls),
                        Vec::new(),
                    ),
                    (
                        Constructor::HttpError(scatto_hir::HttpErrorVariant::Timeout),
                        Vec::new(),
                    ),
                    (
                        Constructor::HttpError(scatto_hir::HttpErrorVariant::Protocol),
                        Vec::new(),
                    ),
                    (
                        Constructor::HttpError(scatto_hir::HttpErrorVariant::BodyLimit),
                        Vec::new(),
                    ),
                    (
                        Constructor::HttpError(scatto_hir::HttpErrorVariant::InvalidUtf8),
                        Vec::new(),
                    ),
                    (
                        Constructor::HttpError(scatto_hir::HttpErrorVariant::Cancelled),
                        Vec::new(),
                    ),
                ],
                rest,
                budget,
            ),
            TypeKind::Opaque(OpaqueKind::DbError) => self.constructor_rows_exhaustive(
                rows,
                &[
                    (
                        Constructor::DbError(scatto_hir::DbErrorVariant::Denied),
                        Vec::new(),
                    ),
                    (
                        Constructor::DbError(scatto_hir::DbErrorVariant::NotFound),
                        Vec::new(),
                    ),
                    (
                        Constructor::DbError(scatto_hir::DbErrorVariant::InvalidPath),
                        Vec::new(),
                    ),
                    (
                        Constructor::DbError(scatto_hir::DbErrorVariant::Limit),
                        Vec::new(),
                    ),
                    (
                        Constructor::DbError(scatto_hir::DbErrorVariant::Sqlite),
                        Vec::new(),
                    ),
                    (
                        Constructor::DbError(scatto_hir::DbErrorVariant::TypeMismatch),
                        Vec::new(),
                    ),
                    (
                        Constructor::DbError(scatto_hir::DbErrorVariant::InvalidUtf8),
                        Vec::new(),
                    ),
                    (
                        Constructor::DbError(scatto_hir::DbErrorVariant::InvalidHandle),
                        Vec::new(),
                    ),
                    (
                        Constructor::DbError(scatto_hir::DbErrorVariant::Closed),
                        Vec::new(),
                    ),
                ],
                rest,
                budget,
            ),
            TypeKind::Opaque(OpaqueKind::HttpMethod | OpaqueKind::ServerMethod) => {
                let constructors = scatto_hir::ServerMethodVariant::ALL.map(|method| {
                    let constructor = if first_type == Type::HttpMethod {
                        Constructor::HttpMethod(method)
                    } else {
                        Constructor::ServerMethod(method)
                    };
                    (constructor, Vec::new())
                });
                self.constructor_rows_exhaustive(rows, &constructors, rest, budget)
            }
            TypeKind::Opaque(OpaqueKind::ServerError) => self.constructor_rows_exhaustive(
                rows,
                &[
                    (
                        Constructor::ServerError(scatto_hir::ServerErrorVariant::InvalidOptions),
                        Vec::new(),
                    ),
                    (
                        Constructor::ServerError(scatto_hir::ServerErrorVariant::InvalidRoute),
                        Vec::new(),
                    ),
                    (
                        Constructor::ServerError(scatto_hir::ServerErrorVariant::DuplicateRoute),
                        Vec::new(),
                    ),
                    (
                        Constructor::ServerError(scatto_hir::ServerErrorVariant::InvalidResponse),
                        Vec::new(),
                    ),
                    (
                        Constructor::ServerError(scatto_hir::ServerErrorVariant::Denied),
                        Vec::new(),
                    ),
                    (
                        Constructor::ServerError(scatto_hir::ServerErrorVariant::Bind),
                        Vec::new(),
                    ),
                    (
                        Constructor::ServerError(scatto_hir::ServerErrorVariant::Limit),
                        Vec::new(),
                    ),
                    (
                        Constructor::ServerError(scatto_hir::ServerErrorVariant::Timeout),
                        Vec::new(),
                    ),
                    (
                        Constructor::ServerError(scatto_hir::ServerErrorVariant::Cancelled),
                        Vec::new(),
                    ),
                    (
                        Constructor::ServerError(scatto_hir::ServerErrorVariant::Io),
                        Vec::new(),
                    ),
                    (
                        Constructor::ServerError(scatto_hir::ServerErrorVariant::Protocol),
                        Vec::new(),
                    ),
                ],
                rest,
                budget,
            ),
            TypeKind::Opaque(OpaqueKind::ServerAction) => self.constructor_rows_exhaustive(
                rows,
                &[
                    (
                        Constructor::ServerAction(scatto_hir::ServerActionVariant::Reply),
                        vec![Type::ServerResponse],
                    ),
                    (
                        Constructor::ServerAction(scatto_hir::ServerActionVariant::Stop),
                        vec![Type::ServerResponse],
                    ),
                ],
                rest,
                budget,
            ),
            TypeKind::Tuple(elements) => {
                let mut expanded = Vec::new();
                for row in rows {
                    let Some(first) = row.first() else {
                        continue;
                    };
                    let mut next = Vec::new();
                    match &first.kind {
                        PatternKindDraft::Wildcard | PatternKindDraft::Binding(_) => {
                            next.extend(elements.iter().map(|_| wildcard_pattern(&first.span)));
                        }
                        PatternKindDraft::Tuple(patterns) if patterns.len() == elements.len() => {
                            next.extend(patterns.iter().cloned());
                        }
                        _ => continue,
                    }
                    next.extend_from_slice(&row[1..]);
                    expanded.push(next);
                }
                let mut nested_types = elements.clone();
                nested_types.extend_from_slice(rest);
                if expanded.is_empty() {
                    Ok(false)
                } else {
                    self.rows_exhaustive(&expanded, &nested_types, budget)
                }
            }
            TypeKind::Option(payload) => self.constructor_rows_exhaustive(
                rows,
                &[
                    (Constructor::OptionNone, Vec::new()),
                    (Constructor::OptionSome, vec![*payload]),
                ],
                rest,
                budget,
            ),
            TypeKind::Result(ok, error) => self.constructor_rows_exhaustive(
                rows,
                &[
                    (Constructor::ResultErr, vec![*error]),
                    (Constructor::ResultOk, vec![*ok]),
                ],
                rest,
                budget,
            ),
            TypeKind::Nominal { declaration, .. } => {
                let Some(info) = self.context.analysis.type_decl(*declaration).cloned() else {
                    return Ok(false);
                };
                if info.kind == scatto_hir::TypeDeclKind::Distinct {
                    let expanded = rows
                        .iter()
                        .filter_map(|row| {
                            let first = row.first()?;
                            matches!(
                                first.kind,
                                PatternKindDraft::Wildcard | PatternKindDraft::Binding(_)
                            )
                            .then(|| row[1..].to_vec())
                        })
                        .collect::<Vec<_>>();
                    return if expanded.is_empty() {
                        Ok(false)
                    } else {
                        self.rows_exhaustive(&expanded, rest, budget)
                    };
                }
                let constructors: Vec<_> = info
                    .variants
                    .iter()
                    .enumerate()
                    .map(|(index, variant)| {
                        (
                            Constructor::Nominal {
                                declaration: *declaration,
                                variant: index as u32,
                            },
                            variant.payload.clone(),
                        )
                    })
                    .collect();
                self.constructor_rows_exhaustive(rows, &constructors, rest, budget)
            }
            TypeKind::Error => Ok(false),
        }
    }

    fn constructor_rows_exhaustive(
        &mut self,
        rows: &[Vec<PatternDraft>],
        constructors: &[(Constructor, Vec<Type>)],
        rest: &[Type],
        budget: &mut usize,
    ) -> Result<bool, CoverageLimitExceeded> {
        for (target, payload) in constructors {
            let mut expanded = Vec::new();
            for row in rows {
                let Some(first) = row.first() else {
                    continue;
                };
                let mut next = Vec::new();
                match &first.kind {
                    PatternKindDraft::Wildcard | PatternKindDraft::Binding(_) => {
                        next.extend(payload.iter().map(|_| wildcard_pattern(&first.span)));
                    }
                    PatternKindDraft::Constructor {
                        target: candidate,
                        payload: patterns,
                    } if candidate == target && patterns.len() == payload.len() => {
                        next.extend(patterns.iter().cloned());
                    }
                    _ => continue,
                }
                next.extend_from_slice(&row[1..]);
                expanded.push(next);
            }
            let mut nested_types = payload.clone();
            nested_types.extend_from_slice(rest);
            if expanded.is_empty() {
                return Ok(false);
            }
            if !self.rows_exhaustive(&expanded, &nested_types, budget)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn check_call(
        &mut self,
        target: &Option<CallTarget>,
        type_arguments: &[Type],
        arguments: &[HirExpr],
        expected: Option<Ty>,
        reachable: bool,
        span: &Span,
    ) -> ExprKindDraft {
        let Some(target) = target else {
            self.internal_error("checked call has no resolved target", span);
            return ExprKindDraft::Invalid;
        };
        if let CallTarget::Builtin(intrinsic) = target
            && (matches!(
                intrinsic,
                BuiltinFunction::TaskJoin2
                    | BuiltinFunction::TaskTryJoin2
                    | BuiltinFunction::TaskTimeout
            ) || *intrinsic == BuiltinFunction::TimeSleep
                || intrinsic.is_http_task()
                || intrinsic.is_http_server_task())
        {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2001,
                format!(
                    "`{}.{}` must be awaited",
                    intrinsic.module().name(),
                    intrinsic.name()
                ),
                Some(span.clone()),
            ));
            return ExprKindDraft::Invalid;
        }
        match target {
            CallTarget::Constructor(constructor) => {
                if !type_arguments.is_empty() {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2006,
                        "constructors infer their type arguments and do not accept an explicit list",
                        Some(span.clone()),
                    ));
                }
                self.check_constructor(
                    *constructor,
                    type_arguments,
                    arguments,
                    expected,
                    reachable,
                    span,
                )
            }
            CallTarget::DistinctConstructor(declaration) => {
                if !type_arguments.is_empty() {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2006,
                        "distinct constructors do not accept type arguments",
                        Some(span.clone()),
                    ));
                    return ExprKindDraft::Invalid;
                }
                let Some(info) = self.context.analysis.type_decl(*declaration).cloned() else {
                    self.internal_error("distinct declaration is missing", span);
                    return ExprKindDraft::Invalid;
                };
                if info.kind != scatto_hir::TypeDeclKind::Distinct {
                    self.internal_error("distinct constructor targets a non-distinct type", span);
                    return ExprKindDraft::Invalid;
                }
                if info.refinement.is_some() {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2031,
                        format!(
                            "refined type `{}` requires the checked `{}.try_from({})` constructor",
                            info.name,
                            info.name,
                            info.underlying_type
                                .map(|ty| self.types.name(ty))
                                .unwrap_or_else(|| "value".to_owned())
                        ),
                        Some(span.clone()),
                    ));
                    return ExprKindDraft::Invalid;
                }
                let Some(underlying_type) = info.underlying_type else {
                    return ExprKindDraft::Invalid;
                };
                let checked = arguments
                    .iter()
                    .enumerate()
                    .map(|(index, argument)| {
                        self.check_expression_expected(
                            argument,
                            reachable,
                            (index == 0).then_some(Ty::Known(underlying_type)),
                        )
                    })
                    .collect::<Vec<_>>();
                if checked.len() != 1 {
                    self.constructor_arity(1, checked.len(), span);
                    return ExprKindDraft::Invalid;
                }
                self.expect_type(
                    checked[0].ty,
                    Ty::Known(underlying_type),
                    &checked[0].span,
                    "distinct constructor argument",
                );
                let result = self.types.nominal(*declaration, Vec::new());
                if let Some(expected) = expected
                    && expected
                        .public()
                        .is_some_and(|ty| type_is_concrete(self.types, ty))
                {
                    self.expect_type(Ty::Known(result), expected, span, "constructor result");
                }
                ExprKindDraft::Call {
                    target: *target,
                    arguments: checked,
                    return_type: Ty::Known(result),
                }
            }
            CallTarget::RefinedTryFrom(declaration) => {
                if !type_arguments.is_empty() {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2006,
                        "refined constructors do not accept type arguments",
                        Some(span.clone()),
                    ));
                    return ExprKindDraft::Invalid;
                }
                let Some(info) = self.context.analysis.type_decl(*declaration).cloned() else {
                    self.internal_error("refined declaration is missing", span);
                    return ExprKindDraft::Invalid;
                };
                if info.kind != scatto_hir::TypeDeclKind::Distinct || info.refinement.is_none() {
                    self.internal_error("refined constructor targets a non-refined type", span);
                    return ExprKindDraft::Invalid;
                }
                let Some(underlying_type) = info.underlying_type else {
                    return ExprKindDraft::Invalid;
                };
                let checked = arguments
                    .iter()
                    .map(|argument| {
                        self.check_expression_expected(
                            argument,
                            reachable,
                            Some(Ty::Known(underlying_type)),
                        )
                    })
                    .collect::<Vec<_>>();
                if checked.len() != 1 {
                    self.constructor_arity(1, checked.len(), span);
                    return ExprKindDraft::Invalid;
                }
                self.expect_type(
                    checked[0].ty,
                    Ty::Known(underlying_type),
                    &checked[0].span,
                    "refined constructor argument",
                );
                let refined = self.types.nominal(*declaration, Vec::new());
                let result = self.types.result(refined, Type::RefinementError);
                if let Some(expected) = expected
                    && expected
                        .public()
                        .is_some_and(|ty| type_is_concrete(self.types, ty))
                {
                    self.expect_type(Ty::Known(result), expected, span, "constructor result");
                }
                ExprKindDraft::Call {
                    target: *target,
                    arguments: checked,
                    return_type: Ty::Known(result),
                }
            }
            CallTarget::Function(function) => {
                let Some(signature) = self.context.signatures.get(function).cloned() else {
                    self.internal_error("call target has no signature", span);
                    return ExprKindDraft::Invalid;
                };
                if signature.type_parameters.is_empty() {
                    if !type_arguments.is_empty() {
                        self.diagnostics.push(Diagnostic::error(
                            DiagnosticCode::E2006,
                            "non-generic functions do not accept type arguments",
                            Some(span.clone()),
                        ));
                    }
                    let ownership_modes = signature
                        .parameter_types
                        .iter()
                        .map(|ty| {
                            if self.types.contains_resource(*ty) {
                                ParameterMode::Consume
                            } else {
                                ParameterMode::Value
                            }
                        })
                        .collect::<Vec<_>>();
                    self.check_concrete_call(
                        CallTarget::Function(*function),
                        &signature.parameter_types,
                        signature.return_type,
                        signature.is_async,
                        &signature.effects,
                        &ownership_modes,
                        Some(&signature.name_span),
                        arguments,
                        reachable,
                        span,
                    )
                } else {
                    self.check_generic_function_call(
                        *function,
                        &signature,
                        type_arguments,
                        arguments,
                        expected,
                        reachable,
                        span,
                    )
                }
            }
            CallTarget::Builtin(function) => {
                if *function == BuiltinFunction::JsonDecode {
                    return self.check_json_decode(type_arguments, arguments, reachable, span);
                }
                if *function == BuiltinFunction::JsonEncode {
                    return self.check_json_encode(type_arguments, arguments, reachable, span);
                }
                if *function == BuiltinFunction::JsonEncodeService {
                    return self.check_json_encode_with_profile(
                        *function,
                        JsonCodecProfile::ServiceContractV1,
                        type_arguments,
                        arguments,
                        reachable,
                        span,
                    );
                }
                if matches!(
                    function,
                    BuiltinFunction::JsonDecodeServiceRequest
                        | BuiltinFunction::JsonDecodeServiceResponse
                ) {
                    return self.check_json_service_decode(
                        *function,
                        type_arguments,
                        arguments,
                        reachable,
                        span,
                    );
                }
                if function.is_generic_container() {
                    return self.check_container_builtin(
                        *function,
                        type_arguments,
                        arguments,
                        expected,
                        reachable,
                        span,
                    );
                }
                if !type_arguments.is_empty() {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2006,
                        "built-in functions do not accept type arguments",
                        Some(span.clone()),
                    ));
                }
                self.check_concrete_call(
                    CallTarget::Builtin(*function),
                    function.parameter_types(),
                    function.return_type(),
                    false,
                    function.effects(),
                    function.parameter_modes(),
                    None,
                    arguments,
                    reachable,
                    span,
                )
            }
        }
    }

    fn check_json_decode(
        &mut self,
        type_arguments: &[Type],
        arguments: &[HirExpr],
        reachable: bool,
        span: &Span,
    ) -> ExprKindDraft {
        if type_arguments.len() != 1 {
            let mut diagnostic = Diagnostic::error(
                DiagnosticCode::E2006,
                format!(
                    "built-in `decode` expects exactly one type argument, found {}",
                    type_arguments.len()
                ),
                Some(span.clone()),
            );
            diagnostic.expected = Some("1".to_owned());
            diagnostic.actual = Some(type_arguments.len().to_string());
            self.diagnostics.push(diagnostic);
            return ExprKindDraft::Invalid;
        }

        let Some(target) = self.resolve_json_codec_target(
            type_arguments[0],
            "decode",
            JsonCodecProfile::General,
            span,
        ) else {
            return ExprKindDraft::Invalid;
        };
        self.check_json_decode_call(
            BuiltinFunction::JsonDecode,
            target,
            arguments,
            reachable,
            span,
        )
    }

    fn check_json_service_decode(
        &mut self,
        function: BuiltinFunction,
        type_arguments: &[Type],
        arguments: &[HirExpr],
        reachable: bool,
        span: &Span,
    ) -> ExprKindDraft {
        let builtin = function.name();
        if type_arguments.len() != 1 {
            let mut diagnostic = Diagnostic::error(
                DiagnosticCode::E2006,
                format!(
                    "built-in {builtin} expects exactly one type argument, found {}",
                    type_arguments.len()
                ),
                Some(span.clone()),
            );
            diagnostic.expected = Some("1".to_owned());
            diagnostic.actual = Some(type_arguments.len().to_string());
            self.diagnostics.push(diagnostic);
            return ExprKindDraft::Invalid;
        }

        let Some(target) = self.resolve_json_codec_target(
            type_arguments[0],
            builtin,
            JsonCodecProfile::ServiceContractV1,
            span,
        ) else {
            return ExprKindDraft::Invalid;
        };
        self.check_json_decode_call(function, target, arguments, reachable, span)
    }

    fn check_json_encode(
        &mut self,
        type_arguments: &[Type],
        arguments: &[HirExpr],
        reachable: bool,
        span: &Span,
    ) -> ExprKindDraft {
        self.check_json_encode_with_profile(
            BuiltinFunction::JsonEncode,
            JsonCodecProfile::General,
            type_arguments,
            arguments,
            reachable,
            span,
        )
    }

    fn check_json_encode_with_profile(
        &mut self,
        function: BuiltinFunction,
        profile: JsonCodecProfile,
        type_arguments: &[Type],
        arguments: &[HirExpr],
        reachable: bool,
        span: &Span,
    ) -> ExprKindDraft {
        let builtin = function.name();
        if type_arguments.len() > 1 {
            let mut diagnostic = Diagnostic::error(
                DiagnosticCode::E2006,
                format!(
                    "built-in {builtin} accepts at most one type argument, found {}",
                    type_arguments.len()
                ),
                Some(span.clone()),
            );
            diagnostic.expected = Some("0 or 1".to_owned());
            diagnostic.actual = Some(type_arguments.len().to_string());
            self.diagnostics.push(diagnostic);
            return ExprKindDraft::Invalid;
        }

        let expected_target = if let Some(target) = type_arguments.first().copied() {
            let Some(target) = self.resolve_json_codec_target(target, builtin, profile, span)
            else {
                return ExprKindDraft::Invalid;
            };
            Some(target)
        } else {
            None
        };

        let errors_before_arguments = self.diagnostics.error_count();
        let mut checked_arguments = Vec::with_capacity(arguments.len());
        for (index, argument) in arguments.iter().enumerate() {
            let expected = if index == 0 {
                expected_target.map(Ty::Known)
            } else {
                None
            };
            checked_arguments.push(self.check_expression_expected(argument, reachable, expected));
        }

        if checked_arguments.len() != 1 {
            let mut diagnostic = Diagnostic::error(
                DiagnosticCode::E2006,
                format!(
                    "built-in {builtin} expects 1 argument, found {}",
                    arguments.len()
                ),
                Some(span.clone()),
            );
            diagnostic.expected = Some("1".to_owned());
            diagnostic.actual = Some(arguments.len().to_string());
            self.diagnostics.push(diagnostic);
            return ExprKindDraft::Invalid;
        }

        let target = match expected_target {
            Some(target) => {
                self.expect_type(
                    checked_arguments[0].ty,
                    Ty::Known(target),
                    &checked_arguments[0].span,
                    "JSON value to encode",
                );
                target
            }
            None => match checked_arguments[0].ty.public() {
                Some(target) => target,
                None => {
                    // Constructors such as `None` already report E2002 at
                    // their own span. Avoid obscuring that useful diagnostic;
                    // add the generic inference error only when checking the
                    // value produced no more specific error.
                    if self.diagnostics.error_count() == errors_before_arguments {
                        self.diagnostics.push(Diagnostic::error(
                            DiagnosticCode::E2002,
                            format!("cannot infer the type argument for std.json.{builtin}<T>"),
                            Some(span.clone()),
                        ));
                    }
                    return ExprKindDraft::Invalid;
                }
            },
        };

        if expected_target.is_none() {
            let Some(_target) = self.resolve_json_codec_target(target, builtin, profile, span)
            else {
                return ExprKindDraft::Invalid;
            };
        }

        ExprKindDraft::Call {
            target: CallTarget::Builtin(function),
            arguments: checked_arguments,
            return_type: Ty::Known(Type::StringJsonResult),
        }
    }

    fn resolve_json_codec_target(
        &mut self,
        type_argument: Type,
        builtin: &str,
        profile: JsonCodecProfile,
        span: &Span,
    ) -> Option<Type> {
        // TypeTable::substitute is recursive without an internal limit. Apply
        // the same preflight and descriptor validation used by decode before
        // accepting either an explicit or inferred encode target.
        let mut work = JsonCodecWork {
            descriptor_bytes: JSON_CODEC_RESULT_ROOT_BYTES,
            profile,
            ..JsonCodecWork::default()
        };
        if let Err(reason) = work.guard_substitution_input(self.types, type_argument, 0) {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2001,
                format!("`std.json.{builtin}<T>` cannot describe this target: {reason}"),
                Some(span.clone()),
            ));
            return None;
        }
        let target = self.types.substitute(type_argument, &self.substitutions);
        if target == Type::Error {
            return None;
        }

        let mut type_nodes = 0;
        let has_open_parameter =
            match preflight_json_codec_type(self.types, target, 0, &mut type_nodes) {
                Ok(has_parameter) => has_parameter,
                Err(reason) => {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2001,
                        format!("`std.json.{builtin}<T>` cannot describe this target: {reason}"),
                        Some(span.clone()),
                    ));
                    return None;
                }
            };
        if has_open_parameter {
            // Defer only the uninstantiated generic template, as for decode.
            // Every concrete generic specialization is validated again.
            if !self.request_instances {
                return Some(target);
            }
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2001,
                format!("`std.json.{builtin}<T>` requires a concrete target type"),
                Some(span.clone()),
            ));
            return None;
        }

        if let Err(reason) =
            validate_json_codec_type(self.types, self.context.analysis, target, 0, &mut work)
        {
            let mut diagnostic = Diagnostic::error(
                DiagnosticCode::E2001,
                format!("`std.json.{builtin}<T>` does not support this target: {reason}"),
                Some(span.clone()),
            );
            diagnostic.expected = Some(
                if matches!(profile, JsonCodecProfile::ServiceContractV1) {
                    "a finite, public ServiceContract v1 type"
                } else if builtin == "decode" {
                    "a finite, public JSON-decodable type"
                } else {
                    "a finite, public JSON-encodable type"
                }
                .to_owned(),
            );
            diagnostic.actual = Some(reason);
            self.diagnostics.push(diagnostic);
            return None;
        }

        Some(target)
    }

    fn check_json_decode_call(
        &mut self,
        function: BuiltinFunction,
        target_type: Type,
        arguments: &[HirExpr],
        reachable: bool,
        span: &Span,
    ) -> ExprKindDraft {
        let result_type = self.types.result(target_type, Type::JsonError);
        self.check_concrete_call(
            CallTarget::Builtin(function),
            &[Type::String],
            result_type,
            false,
            function.effects(),
            function.parameter_modes(),
            None,
            arguments,
            reachable,
            span,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn check_concrete_call(
        &mut self,
        target: CallTarget,
        parameter_types: &[Type],
        return_type: Type,
        is_async: bool,
        effects: &[Effect],
        ownership_modes: &[ParameterMode],
        callee_span: Option<&Span>,
        arguments: &[HirExpr],
        reachable: bool,
        span: &Span,
    ) -> ExprKindDraft {
        let checked_arguments: Vec<_> = arguments
            .iter()
            .enumerate()
            .map(|(index, argument)| {
                self.check_expression_expected(
                    argument,
                    reachable,
                    parameter_types.get(index).copied().map(Ty::from_public),
                )
            })
            .collect();
        if checked_arguments.len() != parameter_types.len() {
            let mut diagnostic = Diagnostic::error(
                DiagnosticCode::E2006,
                format!(
                    "call expects {} argument{}, found {}",
                    parameter_types.len(),
                    if parameter_types.len() == 1 { "" } else { "s" },
                    checked_arguments.len()
                ),
                Some(span.clone()),
            );
            diagnostic.expected = Some(parameter_types.len().to_string());
            diagnostic.actual = Some(checked_arguments.len().to_string());
            self.diagnostics.push(diagnostic);
        }
        for (argument, expected) in checked_arguments
            .iter()
            .zip(parameter_types.iter().copied().map(Ty::from_public))
        {
            self.expect_type(argument.ty, expected, &argument.span, "call argument");
        }
        if reachable {
            for (index, argument) in checked_arguments.iter().enumerate() {
                let Some(expected) = parameter_types.get(index).copied() else {
                    continue;
                };
                if !self.types.contains_resource(expected) {
                    continue;
                }
                if ownership_modes.get(index).copied() == Some(ParameterMode::Borrow) {
                    continue;
                }
                self.move_expression(argument, reachable);
            }
        }

        self.check_call_effects(effects, callee_span, reachable, span);
        let return_type = if is_async {
            self.types.task(return_type)
        } else {
            return_type
        };
        ExprKindDraft::Call {
            target,
            arguments: checked_arguments,
            return_type: Ty::Known(return_type),
        }
    }

    fn container_type_arguments(
        &mut self,
        function: BuiltinFunction,
        type_arguments: &[Type],
        arity: usize,
        span: &Span,
    ) -> Option<Vec<Type>> {
        if type_arguments.is_empty() {
            return Some(Vec::new());
        }
        if type_arguments.len() != arity {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2006,
                format!(
                    "built-in `{}` expects {arity} type argument(s), found {}",
                    function.name(),
                    type_arguments.len()
                ),
                Some(span.clone()),
            ));
            return None;
        }
        Some(type_arguments.to_vec())
    }

    fn check_container_arity(&mut self, expected: usize, actual: usize, span: &Span) {
        if expected == actual {
            return;
        }
        let mut diagnostic = Diagnostic::error(
            DiagnosticCode::E2006,
            format!("call expects {expected} argument(s), found {actual}"),
            Some(span.clone()),
        );
        diagnostic.expected = Some(expected.to_string());
        diagnostic.actual = Some(actual.to_string());
        self.diagnostics.push(diagnostic);
    }

    fn check_hash_key(&mut self, key: Type, span: &Span) {
        let distinct_scalar = self
            .types
            .declaration(key)
            .and_then(|declaration| self.context.analysis.type_decl(declaration))
            .is_some_and(|declaration| {
                declaration.kind == scatto_hir::TypeDeclKind::Distinct
                    && declaration.underlying_type.is_some_and(|underlying| {
                        underlying.is_distinct_underlying()
                            && self.types.is_hash_capable(underlying)
                    })
            });
        if !self.types.is_hash_capable(key) && !distinct_scalar {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2021,
                format!(
                    "Map key type `{}` does not implement the built-in Hash capability",
                    self.types.name(key)
                ),
                Some(span.clone()),
            ));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn check_container_builtin(
        &mut self,
        function: BuiltinFunction,
        type_arguments: &[Type],
        arguments: &[HirExpr],
        expected: Option<Ty>,
        reachable: bool,
        span: &Span,
    ) -> ExprKindDraft {
        let expected_type = expected.and_then(Ty::public);
        match function {
            BuiltinFunction::ArrayEmpty => {
                let Some(explicit_types) =
                    self.container_type_arguments(function, type_arguments, 1, span)
                else {
                    return ExprKindDraft::Invalid;
                };
                let element = explicit_types.first().copied().or_else(|| {
                    expected_type.and_then(|ty| match self.types.kind(ty) {
                        TypeKind::Array(element) => Some(*element),
                        _ => None,
                    })
                });
                let Some(element) = element else {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2002,
                        "array element type is ambiguous; add `Array<T>` or explicit type arguments",
                        Some(span.clone()),
                    ));
                    return ExprKindDraft::Invalid;
                };
                if !type_is_concrete(self.types, element) {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2002,
                        "array element type is not concrete",
                        Some(span.clone()),
                    ));
                    return ExprKindDraft::Invalid;
                }
                self.check_container_arity(0, arguments.len(), span);
                let result = self.types.array(element);
                ExprKindDraft::Call {
                    target: CallTarget::Builtin(function),
                    arguments: Vec::new(),
                    return_type: Ty::Known(result),
                }
            }
            BuiltinFunction::ArrayLen
            | BuiltinFunction::ArrayIsEmpty
            | BuiltinFunction::ArrayContains
            | BuiltinFunction::ArrayGet
            | BuiltinFunction::ArrayPush
            | BuiltinFunction::ArraySet
            | BuiltinFunction::ArraySlice
            | BuiltinFunction::ArrayReverse
            | BuiltinFunction::ArrayConcat => {
                let arity = match function {
                    BuiltinFunction::ArrayLen
                    | BuiltinFunction::ArrayIsEmpty
                    | BuiltinFunction::ArrayReverse => 1,
                    BuiltinFunction::ArrayGet
                    | BuiltinFunction::ArrayPush
                    | BuiltinFunction::ArrayContains
                    | BuiltinFunction::ArrayConcat => 2,
                    BuiltinFunction::ArraySet | BuiltinFunction::ArraySlice => 3,
                    _ => unreachable!("matched array builtin"),
                };
                let Some(explicit_types) =
                    self.container_type_arguments(function, type_arguments, 1, span)
                else {
                    return ExprKindDraft::Invalid;
                };
                self.check_container_arity(arity, arguments.len(), span);
                let explicit_element = explicit_types.first().copied();
                let first_expected =
                    explicit_element.map(|element| Ty::Known(self.types.array(element)));
                let first = arguments.first().map(|argument| {
                    self.check_expression_expected(argument, reachable, first_expected)
                });
                let inferred_element = first
                    .as_ref()
                    .and_then(|argument| argument.ty.public())
                    .and_then(|ty| match self.types.kind(ty) {
                        TypeKind::Array(element) => Some(*element),
                        _ => None,
                    });
                let element = if matches!(
                    function,
                    BuiltinFunction::ArraySlice
                        | BuiltinFunction::ArrayReverse
                        | BuiltinFunction::ArrayConcat
                        | BuiltinFunction::ArrayContains
                ) {
                    explicit_element.or(inferred_element)
                } else {
                    inferred_element.or(explicit_element)
                };
                let Some(element) = element else {
                    if let Some(first) = first
                        && first.ty != Ty::Error
                        && let Some(actual) = first.ty.public()
                    {
                        self.diagnostics.push(Diagnostic::error(
                            DiagnosticCode::E2001,
                            format!(
                                "array operation requires `Array<T>`, found `{}`",
                                self.types.name(actual)
                            ),
                            Some(first.span),
                        ));
                    }
                    return ExprKindDraft::Invalid;
                };
                if !type_is_concrete(self.types, element) {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2002,
                        "array element type is not concrete",
                        Some(span.clone()),
                    ));
                    return ExprKindDraft::Invalid;
                }
                if function == BuiltinFunction::ArrayContains
                    && !self.is_equality_capable(element, 0)
                {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2001,
                        format!(
                            "array.contains requires equality-capable elements, found `{}`",
                            self.types.name(element)
                        ),
                        Some(
                            first
                                .as_ref()
                                .map_or_else(|| span.clone(), |value| value.span.clone()),
                        ),
                    ));
                }
                let mut checked = Vec::with_capacity(arguments.len());
                let array_type = self.types.array(element);
                if let Some(first) = first {
                    self.expect_type(
                        first.ty,
                        Ty::Known(array_type),
                        &first.span,
                        "array argument",
                    );
                    checked.push(first);
                }
                for (index, argument) in arguments.iter().enumerate().skip(1) {
                    let expected = match function {
                        BuiltinFunction::ArrayGet if index == 1 => Some(Ty::Known(Type::Int)),
                        BuiltinFunction::ArrayPush | BuiltinFunction::ArrayContains
                            if index == 1 =>
                        {
                            Some(Ty::Known(element))
                        }
                        BuiltinFunction::ArraySet if index == 1 => Some(Ty::Known(Type::Int)),
                        BuiltinFunction::ArraySet if index == 2 => Some(Ty::Known(element)),
                        BuiltinFunction::ArraySlice => Some(Ty::Known(Type::Int)),
                        BuiltinFunction::ArrayConcat if index == 1 => Some(Ty::Known(array_type)),
                        _ => None,
                    };
                    let checked_argument =
                        self.check_expression_expected(argument, reachable, expected);
                    if let Some(expected) = expected {
                        self.expect_type(
                            checked_argument.ty,
                            expected,
                            &checked_argument.span,
                            "array operation argument",
                        );
                    }
                    checked.push(checked_argument);
                }
                let return_type = match function {
                    BuiltinFunction::ArrayLen => Type::Int,
                    BuiltinFunction::ArrayContains => {
                        self.types.option(element);
                        Type::Bool
                    }
                    BuiltinFunction::ArrayIsEmpty => Type::Bool,
                    BuiltinFunction::ArrayGet => self.types.option(element),
                    BuiltinFunction::ArrayPush | BuiltinFunction::ArrayReverse => array_type,
                    BuiltinFunction::ArrayConcat => {
                        self.types.result(array_type, Type::CollectionError)
                    }
                    BuiltinFunction::ArraySet | BuiltinFunction::ArraySlice => {
                        self.types.result(array_type, Type::IndexError)
                    }
                    _ => unreachable!("matched array builtin"),
                };
                ExprKindDraft::Call {
                    target: CallTarget::Builtin(function),
                    arguments: checked,
                    return_type: Ty::Known(return_type),
                }
            }
            BuiltinFunction::MapEmpty => {
                let Some(explicit_types) =
                    self.container_type_arguments(function, type_arguments, 2, span)
                else {
                    return ExprKindDraft::Invalid;
                };
                let expected_parts = expected_type.and_then(|ty| match self.types.kind(ty) {
                    TypeKind::Map(key, value) => Some((*key, *value)),
                    _ => None,
                });
                let (key, value) = if let Some(key) = explicit_types.first().copied() {
                    (key, explicit_types[1])
                } else if let Some(parts) = expected_parts {
                    parts
                } else {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2002,
                        "map key and value types are ambiguous; add `Map<K, V>` or explicit type arguments",
                        Some(span.clone()),
                    ));
                    return ExprKindDraft::Invalid;
                };
                self.check_hash_key(key, span);
                if !type_is_concrete(self.types, key) || !type_is_concrete(self.types, value) {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2002,
                        "map key or value type is not concrete",
                        Some(span.clone()),
                    ));
                    return ExprKindDraft::Invalid;
                }
                self.check_container_arity(0, arguments.len(), span);
                let result = self.types.map(key, value);
                ExprKindDraft::Call {
                    target: CallTarget::Builtin(function),
                    arguments: Vec::new(),
                    return_type: Ty::Known(result),
                }
            }
            BuiltinFunction::MapGet
            | BuiltinFunction::MapLen
            | BuiltinFunction::MapKeys
            | BuiltinFunction::MapValues
            | BuiltinFunction::MapEntries
            | BuiltinFunction::MapIsEmpty
            | BuiltinFunction::MapContainsKey
            | BuiltinFunction::MapInsert
            | BuiltinFunction::MapRemove => {
                let arity = if function == BuiltinFunction::MapInsert {
                    3
                } else if matches!(
                    function,
                    BuiltinFunction::MapLen
                        | BuiltinFunction::MapKeys
                        | BuiltinFunction::MapValues
                        | BuiltinFunction::MapEntries
                        | BuiltinFunction::MapIsEmpty
                ) {
                    1
                } else {
                    2
                };
                let Some(explicit_types) =
                    self.container_type_arguments(function, type_arguments, 2, span)
                else {
                    return ExprKindDraft::Invalid;
                };
                let explicit_map = explicit_types.first().map(|key| (*key, explicit_types[1]));
                let first_expected =
                    explicit_map.map(|(key, value)| Ty::Known(self.types.map(key, value)));
                let first = arguments.first().map(|argument| {
                    self.check_expression_expected(argument, reachable, first_expected)
                });
                let inferred_map = first
                    .as_ref()
                    .and_then(|argument| argument.ty.public())
                    .and_then(|ty| match self.types.kind(ty) {
                        TypeKind::Map(key, value) => Some((*key, *value)),
                        _ => None,
                    });
                let Some((key, value)) = explicit_map.or(inferred_map) else {
                    if let Some(first) = first
                        && first.ty != Ty::Error
                        && let Some(actual) = first.ty.public()
                    {
                        self.diagnostics.push(Diagnostic::error(
                            DiagnosticCode::E2001,
                            format!(
                                "map operation requires `Map<K, V>`, found `{}`",
                                self.types.name(actual)
                            ),
                            Some(first.span),
                        ));
                    }
                    return ExprKindDraft::Invalid;
                };
                self.check_hash_key(key, span);
                if !type_is_concrete(self.types, key) || !type_is_concrete(self.types, value) {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2002,
                        "map key or value type is not concrete",
                        Some(span.clone()),
                    ));
                    return ExprKindDraft::Invalid;
                }
                self.check_container_arity(arity, arguments.len(), span);
                let mut checked = Vec::with_capacity(arguments.len());
                if let Some(first) = first {
                    let map_type = self.types.map(key, value);
                    self.expect_type(first.ty, Ty::Known(map_type), &first.span, "map argument");
                    checked.push(first);
                }
                for (index, argument) in arguments.iter().enumerate().skip(1) {
                    let expected = match (function, index) {
                        (BuiltinFunction::MapGet, 1)
                        | (BuiltinFunction::MapContainsKey, 1)
                        | (BuiltinFunction::MapRemove, 1)
                        | (BuiltinFunction::MapInsert, 1) => Some(Ty::Known(key)),
                        (BuiltinFunction::MapInsert, 2) => Some(Ty::Known(value)),
                        _ => None,
                    };
                    let checked_argument =
                        self.check_expression_expected(argument, reachable, expected);
                    if let Some(expected) = expected {
                        self.expect_type(
                            checked_argument.ty,
                            expected,
                            &checked_argument.span,
                            "map key/value argument",
                        );
                    }
                    checked.push(checked_argument);
                }
                let map_type = self.types.map(key, value);
                let return_type = if function == BuiltinFunction::MapLen {
                    Type::Int
                } else if function == BuiltinFunction::MapIsEmpty {
                    Type::Bool
                } else if function == BuiltinFunction::MapEntries {
                    let pair = self.types.tuple(vec![key, value]);
                    self.types.array(pair)
                } else if function == BuiltinFunction::MapValues {
                    self.types.array(value)
                } else if function == BuiltinFunction::MapKeys {
                    self.types.array(key)
                } else if function == BuiltinFunction::MapGet {
                    self.types.option(value)
                } else if function == BuiltinFunction::MapContainsKey {
                    Type::Bool
                } else {
                    map_type
                };
                ExprKindDraft::Call {
                    target: CallTarget::Builtin(function),
                    arguments: checked,
                    return_type: Ty::Known(return_type),
                }
            }
            _ => {
                self.internal_error("non-container built-in reached container checker", span);
                ExprKindDraft::Invalid
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn check_generic_function_call(
        &mut self,
        function: FunctionId,
        signature: &SignatureInfo,
        type_arguments: &[Type],
        arguments: &[HirExpr],
        expected: Option<Ty>,
        reachable: bool,
        span: &Span,
    ) -> ExprKindDraft {
        let mut inference = CallInference::new(&signature.type_parameters);
        if !type_arguments.is_empty() {
            if type_arguments.len() != signature.type_parameters.len() {
                let mut diagnostic = Diagnostic::error(
                    DiagnosticCode::E2006,
                    format!(
                        "generic function expects {} type argument(s), found {}",
                        signature.type_parameters.len(),
                        type_arguments.len()
                    ),
                    Some(span.clone()),
                );
                diagnostic.expected = Some(signature.type_parameters.len().to_string());
                diagnostic.actual = Some(type_arguments.len().to_string());
                self.diagnostics.push(diagnostic);
                return ExprKindDraft::Invalid;
            }
            inference.bind_explicit(&signature.type_parameters, type_arguments);
        }
        if let Some(expected) = expected.and_then(Ty::public) {
            inference.unify(signature.return_type, expected, self.types);
        }

        let mut checked: Vec<Option<ExprDraft>> =
            arguments.iter().map(|_| None).collect::<Vec<_>>();
        let mut deferred = Vec::new();
        for (index, argument) in arguments.iter().enumerate() {
            let Some(pattern) = signature.parameter_types.get(index).copied() else {
                let checked_argument = self.check_expression(argument, reachable);
                checked[index] = Some(checked_argument);
                continue;
            };
            let substituted = inference.substitute(self.types, pattern);
            if expression_is_literal_only(argument) && inference.unresolved(self.types, substituted)
            {
                deferred.push(index);
                continue;
            }
            let checked_argument =
                self.check_expression_expected(argument, reachable, Some(Ty::Known(substituted)));
            if let Some(actual) = checked_argument.ty.public() {
                inference.unify(pattern, actual, self.types);
            }
            checked[index] = Some(checked_argument);
        }
        for index in deferred {
            let argument = &arguments[index];
            let Some(pattern) = signature.parameter_types.get(index).copied() else {
                continue;
            };
            let substituted = inference.substitute(self.types, pattern);
            let expected_argument =
                (!inference.unresolved(self.types, substituted)).then_some(Ty::Known(substituted));
            let checked_argument =
                self.check_expression_expected(argument, reachable, expected_argument);
            if let Some(actual) = checked_argument.ty.public() {
                inference.unify(pattern, actual, self.types);
            }
            checked[index] = Some(checked_argument);
        }

        if arguments.len() != signature.parameter_types.len() {
            let mut diagnostic = Diagnostic::error(
                DiagnosticCode::E2006,
                format!(
                    "call expects {} argument{}, found {}",
                    signature.parameter_types.len(),
                    if signature.parameter_types.len() == 1 {
                        ""
                    } else {
                        "s"
                    },
                    arguments.len()
                ),
                Some(span.clone()),
            );
            diagnostic.expected = Some(signature.parameter_types.len().to_string());
            diagnostic.actual = Some(arguments.len().to_string());
            self.diagnostics.push(diagnostic);
        }

        let unresolved = signature
            .type_parameters
            .iter()
            .filter(|parameter| !inference.substitutions.contains_key(&parameter.id))
            .map(|parameter| parameter.name.as_str())
            .collect::<Vec<_>>();
        if !unresolved.is_empty() {
            let names = unresolved.join(", ");
            let mut diagnostic = Diagnostic::error(
                DiagnosticCode::E2002,
                format!(
                    "generic call has unresolved type parameter{}: {names}",
                    if unresolved.len() == 1 { "" } else { "s" }
                ),
                Some(span.clone()),
            );
            diagnostic.actual = Some(names);
            self.diagnostics.push(diagnostic);
            return ExprKindDraft::Invalid;
        }

        let parameter_types = signature
            .parameter_types
            .iter()
            .map(|ty| inference.substitute(self.types, *ty))
            .collect::<Vec<_>>();
        let return_type = inference.substitute(self.types, signature.return_type);
        let checked_arguments = checked.into_iter().collect::<Option<Vec<_>>>();
        let Some(checked_arguments) = checked_arguments else {
            self.internal_error("generic call did not check every argument", span);
            return ExprKindDraft::Invalid;
        };
        for (argument, expected) in checked_arguments
            .iter()
            .zip(parameter_types.iter().copied())
        {
            self.expect_type(
                argument.ty,
                Ty::Known(expected),
                &argument.span,
                "call argument",
            );
        }
        if reachable {
            for (argument, expected) in checked_arguments
                .iter()
                .zip(parameter_types.iter().copied())
            {
                if self.types.contains_resource(expected) {
                    self.move_expression(argument, reachable);
                }
            }
        }

        let mut call_target = CallTarget::Function(function);
        if self.request_instances {
            let arguments = signature
                .type_parameters
                .iter()
                .map(|parameter| inference.substitutions[&parameter.id])
                .collect::<Vec<_>>();
            let retained = parameter_types
                .iter()
                .copied()
                .chain(std::iter::once(return_type))
                .find(|ty| !type_is_concrete(self.types, *ty));
            if let Some(ty) = retained {
                self.diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E2002,
                    format!(
                        "generic instantiation retained a type parameter in `{}`",
                        self.types.name(ty)
                    ),
                    Some(span.clone()),
                ));
            } else {
                let instantiations = &mut *self.instantiations;
                if let Some(instance) = instantiations.request(
                    function,
                    arguments,
                    self.types,
                    &self.instance_stack,
                    span,
                    self.diagnostics,
                ) {
                    call_target = CallTarget::Function(instance);
                }
            }
        }

        self.check_call_effects(
            &signature.effects,
            Some(&signature.name_span),
            reachable,
            span,
        );
        ExprKindDraft::Call {
            target: call_target,
            arguments: checked_arguments,
            return_type: Ty::Known(return_type),
        }
    }

    fn check_call_effects(
        &mut self,
        effects: &[Effect],
        callee_span: Option<&Span>,
        reachable: bool,
        span: &Span,
    ) {
        if reachable {
            self.actual_effects.extend(effects.iter().copied());
            for effect in effects {
                if !self.declared_effects.contains(effect) {
                    let mut diagnostic = Diagnostic::error(
                        DiagnosticCode::E3001,
                        format!(
                            "call requires effect `{}` which is absent from the function contract",
                            effect_name(*effect)
                        ),
                        Some(span.clone()),
                    );
                    diagnostic.expected = Some(format!("effects [{}]", effect_name(*effect)));
                    diagnostic.actual = Some(format!(
                        "effects [{}]",
                        self.declared_effects
                            .iter()
                            .map(|effect| effect_name(*effect))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                    if let Some(callee_span) = &callee_span {
                        diagnostic.related.push(RelatedDiagnostic {
                            span: (*callee_span).clone(),
                            message: "called function declares this effect".to_owned(),
                        });
                    }
                    self.diagnostics.push(diagnostic);
                }
            }
        }
    }

    fn check_unary(
        &mut self,
        operator: UnaryOp,
        operand: &HirExpr,
        expected: Option<Ty>,
        reachable: bool,
        span: &Span,
    ) -> ExprKindDraft {
        if operator == UnaryOp::Not {
            let operand = self.check_expression_expected(operand, reachable, Some(Ty::Bool));
            self.expect_type(operand.ty, Ty::Bool, &operand.span, "unary operand");
            return ExprKindDraft::Unary(operator, Box::new(operand));
        }

        let expected_type = expected
            .and_then(Ty::public)
            .filter(|ty| is_numeric_type(self.types, *ty));
        if let HirExprKind::Int(text) = &operand.kind {
            let expected_type = expected_type.unwrap_or(Type::Int);
            let Some(value) = parse_negated_integer_literal(text, expected_type, self.types) else {
                self.diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E2004,
                    format!(
                        "negative integer literal is outside the range of `{}`",
                        self.types.name(expected_type)
                    ),
                    Some(span.clone()),
                ));
                return ExprKindDraft::Invalid;
            };
            return ExprKindDraft::Int(value, expected_type);
        }
        let operand = if let Some(expected_type) = expected_type {
            self.check_expression_expected(operand, reachable, Some(Ty::Known(expected_type)))
        } else {
            self.check_expression(operand, reachable)
        };
        if let Some(operand_type) = operand.ty.public()
            && !is_numeric_type(self.types, operand_type)
        {
            if let Some(expected_type) = expected_type {
                self.type_mismatch_at(
                    operand_type,
                    expected_type,
                    operand.span.clone(),
                    "unary operand",
                );
            } else {
                self.diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E2001,
                    format!(
                        "unary minus requires a numeric operand, found `{}`",
                        self.types.name(operand_type)
                    ),
                    Some(operand.span.clone()),
                ));
            }
        }
        ExprKindDraft::Unary(operator, Box::new(operand))
    }

    fn check_binary_expression(
        &mut self,
        operator: BinaryOp,
        left: &HirExpr,
        right: &HirExpr,
        expected: Option<Ty>,
        reachable: bool,
        span: &Span,
    ) -> ExprKindDraft {
        if matches!(operator, BinaryOp::And | BinaryOp::Or) {
            let left_constant = constant_bool(left);
            let left = self.check_expression_expected(left, reachable, Some(Ty::Bool));
            let right_reachable = reachable
                && match operator {
                    BinaryOp::And => left_constant != Some(false),
                    BinaryOp::Or => left_constant != Some(true),
                    _ => true,
                };
            let conditional_base = left_constant.is_none().then(|| self.ownership_snapshot());
            let right = self.check_expression_expected(right, right_reachable, Some(Ty::Bool));
            if let Some(base) = conditional_base {
                if reachable {
                    let right_ownership = self.ownership_snapshot();
                    self.merge_ownership(
                        &base,
                        &[base.clone(), right_ownership],
                        span,
                        "short-circuit operand",
                    );
                } else {
                    self.restore_ownership(&base);
                }
            }
            return self.check_binary(operator, left, right);
        }

        let numeric_hint = expected
            .and_then(Ty::public)
            .filter(|ty| is_numeric_type(self.types, *ty));
        let (left, right) = if let Some(hint) = numeric_hint {
            (
                self.check_expression_expected(left, reachable, Some(Ty::Known(hint))),
                self.check_expression_expected(right, reachable, Some(Ty::Known(hint))),
            )
        } else if (expression_is_hole(left) && !expression_is_hole(right))
            || (expression_is_literal_only(left)
                && !expression_is_hole(left)
                && !expression_is_literal_only(right)
                && !expression_is_hole(right))
        {
            let right = self.check_expression(right, reachable);
            let left = self.check_expression_expected(left, reachable, Some(right.ty));
            (left, right)
        } else {
            let left = self.check_expression(left, reachable);
            let right = self.check_expression_expected(right, reachable, Some(left.ty));
            (left, right)
        };
        self.check_binary(operator, left, right)
    }

    fn check_binary(
        &mut self,
        operator: BinaryOp,
        left: ExprDraft,
        right: ExprDraft,
    ) -> ExprKindDraft {
        let left_type = left.ty.public();
        let right_type = right.ty.public();
        match operator {
            BinaryOp::And | BinaryOp::Or => {
                self.expect_type(left.ty, Ty::Bool, &left.span, "left operand");
                self.expect_type(right.ty, Ty::Bool, &right.span, "right operand");
            }
            BinaryOp::Add
            | BinaryOp::Subtract
            | BinaryOp::Multiply
            | BinaryOp::Divide
            | BinaryOp::Remainder => {
                if let (Some(left_type), Some(right_type)) = (left_type, right_type) {
                    if left_type != right_type {
                        self.type_mismatch_at(
                            left_type,
                            right_type,
                            right.span.clone(),
                            "arithmetic operands must have the same type",
                        );
                    } else if !is_numeric_type(self.types, left_type) {
                        self.diagnostics.push(Diagnostic::error(
                            DiagnosticCode::E2001,
                            format!(
                                "arithmetic requires a numeric operand, found `{}`",
                                self.types.name(left_type)
                            ),
                            Some(left.span.clone()),
                        ));
                    } else if operator == BinaryOp::Remainder
                        && !self.types.kind(left_type).is_integer()
                    {
                        self.diagnostics.push(Diagnostic::error(
                            DiagnosticCode::E2001,
                            "`%` is only defined for integer types",
                            Some(left.span.clone()),
                        ));
                    }
                }
            }
            BinaryOp::Less | BinaryOp::LessEqual | BinaryOp::Greater | BinaryOp::GreaterEqual => {
                if let (Some(left_type), Some(right_type)) = (left_type, right_type) {
                    if left_type != right_type {
                        self.type_mismatch_at(
                            left_type,
                            right_type,
                            right.span.clone(),
                            "comparison operands must have the same type",
                        );
                    } else if !is_numeric_type(self.types, left_type) {
                        self.diagnostics.push(Diagnostic::error(
                            DiagnosticCode::E2001,
                            "ordering comparisons require numeric operands",
                            Some(left.span.clone()),
                        ));
                    }
                }
            }
            BinaryOp::Equal | BinaryOp::NotEqual => {
                if let (Some(left_type), Some(right_type)) = (left_type, right_type) {
                    if left_type != right_type {
                        self.type_mismatch_at(
                            left_type,
                            right_type,
                            right.span.clone(),
                            "equality operands must have the same type",
                        );
                    } else if !self.is_equality_capable(left_type, 0) {
                        self.diagnostics.push(Diagnostic::error(
                            DiagnosticCode::E2001,
                            format!(
                                "type `{}` does not support equality",
                                self.types.name(left_type)
                            ),
                            Some(left.span.clone()),
                        ));
                    }
                }
            }
        }
        ExprKindDraft::Binary(operator, Box::new(left), Box::new(right))
    }

    fn expression_type(&mut self, kind: &ExprKindDraft) -> Ty {
        match kind {
            ExprKindDraft::Unit => Ty::Unit,
            ExprKindDraft::Bool(_) => Ty::Bool,
            ExprKindDraft::Int(_, ty) | ExprKindDraft::Float(_, ty) => Ty::Known(*ty),
            ExprKindDraft::String(_) => Ty::Known(Type::String),
            ExprKindDraft::Hole(ty) => *ty,
            ExprKindDraft::Local(_, ty) | ExprKindDraft::Struct { ty, .. } => *ty,
            ExprKindDraft::Group(inner) => inner.ty,
            ExprKindDraft::Tuple(elements) => {
                let elements = elements
                    .iter()
                    .map(|element| element.ty.public().unwrap_or(Type::Error))
                    .collect();
                Ty::Known(self.types.tuple(elements))
            }
            ExprKindDraft::Field { ty, .. }
            | ExprKindDraft::DistinctValue { ty, .. }
            | ExprKindDraft::TupleField { ty, .. }
            | ExprKindDraft::Constructor { ty, .. }
            | ExprKindDraft::Await { ty, .. }
            | ExprKindDraft::Try { ty, .. }
            | ExprKindDraft::Match { ty, .. }
            | ExprKindDraft::TaskIntrinsic { ty, .. }
            | ExprKindDraft::TimeSleep { ty, .. }
            | ExprKindDraft::ServerRun { ty, .. } => *ty,
            ExprKindDraft::Call { return_type, .. } => *return_type,
            ExprKindDraft::Unary(UnaryOp::Negate, operand) => operand.ty,
            ExprKindDraft::Unary(UnaryOp::Not, _) => Ty::Bool,
            ExprKindDraft::Binary(
                BinaryOp::Add
                | BinaryOp::Subtract
                | BinaryOp::Multiply
                | BinaryOp::Divide
                | BinaryOp::Remainder,
                left,
                _,
            ) => left.ty,
            ExprKindDraft::Binary(_, _, _) => Ty::Bool,
            ExprKindDraft::Invalid => Ty::Error,
        }
    }

    fn expect_type(&mut self, actual: Ty, expected: Ty, span: &Span, context: &str) {
        if actual != Ty::Error
            && expected != Ty::Error
            && actual != expected
            && let (Some(actual), Some(expected)) = (actual.public(), expected.public())
        {
            self.type_mismatch_at(actual, expected, span.clone(), context);
        }
    }

    fn type_mismatch_at(&mut self, actual: Type, expected: Type, span: Span, context: &str) {
        let actual_name = self.types.name(actual);
        let expected_name = self.types.name(expected);
        let mut diagnostic = Diagnostic::error(
            DiagnosticCode::E2001,
            format!(
                "type mismatch in {context}: expected `{expected_name}`, found `{actual_name}`"
            ),
            Some(span),
        );
        diagnostic.expected = Some(expected_name);
        diagnostic.actual = Some(actual_name);
        self.diagnostics.push(diagnostic);
    }

    fn expect_condition(&mut self, actual: Ty, span: &Span, context: &str) {
        if actual != Ty::Bool && actual != Ty::Error {
            let actual_name = actual
                .public()
                .map(|ty| self.types.name(ty))
                .unwrap_or_else(|| "<error>".to_owned());
            let mut diagnostic = Diagnostic::error(
                DiagnosticCode::E2003,
                format!("{context} condition must be `Bool`, found `{actual_name}`"),
                Some(span.clone()),
            );
            diagnostic.expected = Some("Bool".to_owned());
            diagnostic.actual = Some(actual_name);
            self.diagnostics.push(diagnostic);
        }
    }

    fn is_equality_capable(&mut self, ty: Type, depth: usize) -> bool {
        if depth >= 128 {
            return false;
        }
        let kind = self.types.kind(ty).clone();
        match kind {
            TypeKind::Unit
            | TypeKind::Bool
            | TypeKind::Integer { .. }
            | TypeKind::Float { .. }
            | TypeKind::NumericError
            | TypeKind::String
            | TypeKind::Bytes
            | TypeKind::TextError
            | TypeKind::CharsetError
            | TypeKind::IndexError
            | TypeKind::CollectionError
            | TypeKind::FsError
            | TypeKind::EnvError
            | TypeKind::RandomError
            | TypeKind::JsonError
            | TypeKind::CompressError
            | TypeKind::ProcessError
            | TypeKind::TomlError
            | TypeKind::TomlSchemaError
            | TypeKind::HtmlError
            | TypeKind::RegexError
            | TypeKind::PathError
            | TypeKind::Opaque(OpaqueKind::HttpMethod)
            | TypeKind::TaskError => true,
            TypeKind::Tuple(elements) => elements
                .iter()
                .copied()
                .all(|element| self.is_equality_capable(element, depth + 1)),
            TypeKind::Option(payload) => self.is_equality_capable(payload, depth + 1),
            TypeKind::Result(ok, error) => {
                self.is_equality_capable(ok, depth + 1)
                    && self.is_equality_capable(error, depth + 1)
            }
            TypeKind::Array(_)
            | TypeKind::Map(_, _)
            | TypeKind::JsonValue
            | TypeKind::HtmlDocument
            | TypeKind::HtmlNode
            | TypeKind::RegexPattern
            | TypeKind::Task(_)
            | TypeKind::Opaque(_)
            | TypeKind::Resource(_) => false,
            TypeKind::Parameter(_) => false,
            TypeKind::Nominal {
                declaration,
                arguments,
            } => {
                let Some(info) = self.context.analysis.type_decl(declaration).cloned() else {
                    return false;
                };
                if info.type_parameters.len() != arguments.len() {
                    return false;
                }
                let members = match info.kind {
                    scatto_hir::TypeDeclKind::Struct => {
                        info.fields.iter().map(|field| field.ty).collect::<Vec<_>>()
                    }
                    scatto_hir::TypeDeclKind::Enum => info
                        .variants
                        .iter()
                        .flat_map(|variant| variant.payload.iter().copied())
                        .collect::<Vec<_>>(),
                    scatto_hir::TypeDeclKind::Distinct => {
                        info.underlying_type.into_iter().collect()
                    }
                    scatto_hir::TypeDeclKind::Alias => info.underlying_type.into_iter().collect(),
                };
                members.into_iter().all(|member| {
                    let Some(member) = self.nominal_argument_type(ty, member) else {
                        return false;
                    };
                    self.is_equality_capable(member, depth + 1)
                })
            }
            TypeKind::Error => false,
        }
    }

    fn return_type(&self) -> Ty {
        self.return_type
    }

    fn local(&self, id: LocalId) -> Option<&LocalState> {
        self.locals.get(id.as_u32() as usize)?.as_ref()
    }

    fn local_mut(&mut self, id: LocalId) -> Option<&mut LocalState> {
        self.locals.get_mut(id.as_u32() as usize)?.as_mut()
    }

    fn use_local(&mut self, id: LocalId, span: &Span) -> Ty {
        let mut consumed = None;
        let ty = {
            let Some(local) = self.local_mut(id) else {
                self.internal_error("resolved local is absent from the local table", span);
                return Ty::Error;
            };
            local.used = true;
            if local.ownership == Ownership::Consumed && !local.consumed_reported {
                local.consumed_reported = true;
                consumed = Some(local.name.clone());
            }
            local.ty
        };
        if let Some(name) = consumed {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E4001,
                format!("affine resource `{name}` is used after it was consumed"),
                Some(span.clone()),
            ));
        }
        if let Some(ty) = ty {
            ty
        } else {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E9001,
                "local read has no inferred type",
                Some(span.clone()),
            ));
            Ty::Error
        }
    }

    fn register_scope_resource(&mut self, local: LocalId, using: bool) {
        let Some(scope) = self.scopes.last_mut() else {
            return;
        };
        let resources = if using {
            &mut scope.using_resources
        } else {
            &mut scope.ordinary_resources
        };
        if !resources.contains(&local) {
            resources.push(local);
        }
    }

    fn register_scope_local(&mut self, local: LocalId) {
        if let Some(scope) = self.scopes.last_mut()
            && !scope.locals.contains(&local)
        {
            scope.locals.push(local);
        }
    }

    fn register_scope_task(&mut self, local: LocalId) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.tasks.push(local);
        }
    }

    fn ownership_snapshot(&self) -> Vec<Option<OwnershipSnapshotEntry>> {
        self.locals
            .iter()
            .map(|local| {
                local.as_ref().map(|local| OwnershipSnapshotEntry {
                    ownership: local.ownership,
                    task: local.task,
                    consumed_reported: local.consumed_reported,
                    task_reported: local.task_reported,
                })
            })
            .collect()
    }

    fn restore_ownership(&mut self, snapshot: &[Option<OwnershipSnapshotEntry>]) {
        for (local, entry) in self.locals.iter_mut().zip(snapshot) {
            let (Some(local), Some(entry)) = (local, entry) else {
                continue;
            };
            local.ownership = entry.ownership;
            local.task = entry.task;
            local.consumed_reported = entry.consumed_reported;
            local.task_reported = entry.task_reported;
        }
    }

    fn merge_ownership(
        &mut self,
        base: &[Option<OwnershipSnapshotEntry>],
        continuing: &[Vec<Option<OwnershipSnapshotEntry>>],
        span: &Span,
        context: &str,
    ) {
        let mut merged = base.to_vec();
        for (index, base_entry) in base.iter().copied().enumerate() {
            let Some(base_entry) = base_entry else {
                continue;
            };
            if !matches!(base_entry.ownership, Ownership::Live | Ownership::Consumed) {
                continue;
            }
            let mut state = None;
            let mut mismatch = false;
            for branch in continuing {
                let Some(branch) = branch.get(index).copied().flatten() else {
                    mismatch = true;
                    break;
                };
                match state {
                    Some(current) if current != branch.ownership => {
                        mismatch = true;
                        break;
                    }
                    Some(_) => {}
                    None => state = Some(branch.ownership),
                }
            }
            if mismatch {
                let Some(local_id) = self
                    .locals
                    .get(index)
                    .and_then(Option::as_ref)
                    .map(|local| local.id)
                else {
                    continue;
                };
                let Some(local) = self.local(local_id) else {
                    continue;
                };
                let name = local.name.clone();
                let local_span = local.span.clone();
                let mut diagnostic = Diagnostic::error(
                    DiagnosticCode::E4002,
                    format!(
                        "affine resource `{name}` is not discharged consistently across {context}"
                    ),
                    Some(span.clone()),
                );
                diagnostic.related.push(RelatedDiagnostic {
                    span: local_span,
                    message: "resource declared here".to_owned(),
                });
                self.diagnostics.push(diagnostic);
            } else if let (Some(state), Some(entry)) = (state, merged[index].as_mut()) {
                entry.ownership = state;
            }
        }
        for (index, base_entry) in base.iter().copied().enumerate() {
            let Some(base_entry) = base_entry else {
                continue;
            };
            if !matches!(
                base_entry.task,
                TaskOwnership::Live | TaskOwnership::Consumed
            ) {
                continue;
            }
            let mut state = None;
            let mut mismatch = false;
            for branch in continuing {
                let Some(branch) = branch.get(index).copied().flatten() else {
                    mismatch = true;
                    break;
                };
                match state {
                    Some(current) if current != branch.task => {
                        mismatch = true;
                        break;
                    }
                    Some(_) => {}
                    None => state = Some(branch.task),
                }
            }
            if mismatch {
                let Some(local_id) = self
                    .locals
                    .get(index)
                    .and_then(Option::as_ref)
                    .map(|local| local.id)
                else {
                    continue;
                };
                let Some(local) = self.local(local_id) else {
                    continue;
                };
                let mut diagnostic = Diagnostic::error(
                    DiagnosticCode::E5002,
                    format!(
                        "task `{}` is not consistently awaited or cancelled across {context}",
                        local.name
                    ),
                    Some(span.clone()),
                );
                diagnostic.related.push(RelatedDiagnostic {
                    span: local.span.clone(),
                    message: "task declared here".to_owned(),
                });
                self.diagnostics.push(diagnostic);
                if let Some(entry) = merged[index].as_mut() {
                    entry.task_reported = true;
                }
            } else if let (Some(state), Some(entry)) = (state, merged[index].as_mut()) {
                entry.task = state;
            }
        }
        self.restore_ownership(&merged);
    }

    fn reject_loop_ownership_changes(
        &mut self,
        base: &[Option<OwnershipSnapshotEntry>],
        span: &Span,
        message: &str,
    ) {
        let current = self.ownership_snapshot();
        for (index, base_entry) in base.iter().copied().enumerate() {
            let Some(base_entry) = base_entry else {
                continue;
            };
            if !matches!(base_entry.ownership, Ownership::Live | Ownership::Consumed) {
                continue;
            }
            let current_entry = current.get(index).copied().flatten();
            if current_entry.is_some_and(|entry| entry.ownership != base_entry.ownership) {
                let Some(local_id) = self
                    .locals
                    .get(index)
                    .and_then(Option::as_ref)
                    .map(|local| local.id)
                else {
                    continue;
                };
                let Some(local) = self.local(local_id) else {
                    continue;
                };
                let name = local.name.clone();
                let local_span = local.span.clone();
                let mut diagnostic = Diagnostic::error(
                    DiagnosticCode::E4002,
                    format!("{message}: `{name}`"),
                    Some(span.clone()),
                );
                diagnostic.related.push(RelatedDiagnostic {
                    span: local_span,
                    message: "resource declared here".to_owned(),
                });
                self.diagnostics.push(diagnostic);
            }
        }
        for (index, base_entry) in base.iter().copied().enumerate() {
            let Some(base_entry) = base_entry else {
                continue;
            };
            if !matches!(
                base_entry.task,
                TaskOwnership::Live | TaskOwnership::Consumed
            ) {
                continue;
            }
            let current_entry = current.get(index).copied().flatten();
            if current_entry.is_some_and(|entry| entry.task != base_entry.task) {
                let Some(local_id) = self
                    .locals
                    .get(index)
                    .and_then(Option::as_ref)
                    .map(|local| local.id)
                else {
                    continue;
                };
                let Some(local) = self.local(local_id) else {
                    continue;
                };
                self.diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E5002,
                    format!("{message}: task `{}`", local.name),
                    Some(span.clone()),
                ));
            }
        }
        self.restore_ownership(base);
    }

    fn require_scope_discharged(&mut self, scope: usize, span: &Span) {
        let resources = self
            .scopes
            .get(scope)
            .map(|scope| scope.ordinary_resources.clone())
            .unwrap_or_default();
        for local in resources {
            self.require_local_discharged(local, span, "before leaving its lexical scope");
        }
    }

    fn require_scope_tasks_discharged(&mut self, scope: usize, span: &Span) {
        let tasks = self
            .scopes
            .get(scope)
            .map(|scope| scope.tasks.clone())
            .unwrap_or_default();
        for local in tasks {
            self.require_local_task_discharged(local, span, "before leaving its lexical scope");
        }
    }

    fn require_tasks_discharged_from(&mut self, from: usize, span: &Span, reason: &str) {
        let tasks = self
            .scopes
            .iter()
            .skip(from)
            .flat_map(|scope| scope.tasks.iter().copied())
            .collect::<BTreeSet<_>>();
        for local in tasks {
            self.require_local_task_discharged(local, span, reason);
        }
    }

    fn require_discharged_from(
        &mut self,
        from: usize,
        span: &Span,
        reason: &str,
        task_terminates: bool,
    ) {
        let resources = self
            .scopes
            .iter()
            .skip(from)
            .flat_map(|scope| scope.ordinary_resources.iter().copied())
            .collect::<BTreeSet<_>>();
        for local in resources {
            if task_terminates
                && self.is_async
                && self.local(local).is_some_and(|state| {
                    state.kind != LocalKind::Parameter
                        && state.ty == Some(Ty::Known(Type::ResponseStream))
                })
            {
                // ADR 0094 registers this direct stream with the task; normal
                // completion or `?` error propagation releases it after the
                // task record is removed. Scope exits and loop edges still
                // require an explicit/using close while the task remains live.
                continue;
            }
            if task_terminates
                && self.is_async
                && self.local(local).is_some_and(|state| {
                    state.kind != LocalKind::Parameter
                        && state.ty == Some(Ty::Known(Type::SqliteConnection))
                })
            {
                // ADR 0130 records the direct connection in the task and
                // closes it after task completion, including `?` propagation.
                // Scope exits and loop edges still require an explicit/using
                // close while the task remains live.
                continue;
            }
            self.require_local_discharged(local, span, reason);
        }
    }

    fn require_local_discharged(&mut self, local: LocalId, span: &Span, reason: &str) {
        let Some(state) = self.local(local) else {
            return;
        };
        if state.ownership != Ownership::Live {
            return;
        }
        let name = state.name.clone();
        let local_span = state.span.clone();
        let mut diagnostic = Diagnostic::error(
            DiagnosticCode::E4002,
            format!("affine resource `{name}` is not discharged {reason}"),
            Some(span.clone()),
        );
        diagnostic.related.push(RelatedDiagnostic {
            span: local_span,
            message: "resource declared here".to_owned(),
        });
        self.diagnostics.push(diagnostic);
    }

    fn require_local_task_discharged(&mut self, local: LocalId, span: &Span, reason: &str) {
        let Some(state) = self.local(local) else {
            return;
        };
        if state.task != TaskOwnership::Live || state.task_reported {
            return;
        }
        let mut diagnostic = Diagnostic::error(
            DiagnosticCode::E5002,
            format!("task `{}` is not awaited {reason}", state.name),
            Some(span.clone()),
        );
        diagnostic.related.push(RelatedDiagnostic {
            span: state.span.clone(),
            message: "task created here".to_owned(),
        });
        self.diagnostics.push(diagnostic);
        if let Some(state) = self.local_mut(local) {
            state.task_reported = true;
        }
    }

    fn close_scope(&mut self, scope: usize) {
        let Some(frame) = self.scopes.get(scope).cloned() else {
            return;
        };
        for local in frame
            .ordinary_resources
            .into_iter()
            .chain(frame.using_resources)
        {
            if let Some(state) = self.local_mut(local) {
                state.ownership = Ownership::Consumed;
            }
        }
        for local in frame.tasks {
            if let Some(state) = self.local_mut(local) {
                state.task = TaskOwnership::Consumed;
            }
        }
    }

    fn move_expression(&mut self, expression: &ExprDraft, reachable: bool) {
        if !reachable {
            return;
        }
        let public = expression.ty.public();
        let resource = public.is_some_and(|ty| self.types.contains_resource(ty));
        let task = public.is_some_and(|ty| self.types.task_payload(ty).is_some());
        if !resource && !task {
            return;
        }
        match &expression.kind {
            ExprKindDraft::Local(local, _) => {
                if resource {
                    self.move_local(*local, &expression.span);
                }
                if task {
                    self.move_task_local(*local, &expression.span);
                }
            }
            ExprKindDraft::Group(inner) => self.move_expression(inner, reachable),
            _ => {}
        }
    }

    fn move_task_expression(&mut self, expression: &ExprDraft, reachable: bool) {
        if !reachable {
            return;
        }
        match &expression.kind {
            ExprKindDraft::Local(local, _) => self.move_task_local(*local, &expression.span),
            ExprKindDraft::Group(inner) => self.move_task_expression(inner, reachable),
            _ => {}
        }
    }

    fn reject_resources_across_await(&mut self, span: &Span) {
        let live = self
            .scopes
            .iter()
            .flat_map(|scope| {
                scope
                    .using_resources
                    .iter()
                    .map(|id| (*id, true))
                    .chain(scope.ordinary_resources.iter().map(|id| (*id, false)))
            })
            .filter_map(|(id, using)| {
                let local = self.local(id)?;
                let task_owned_stream = self.is_async
                    && local.kind != LocalKind::Parameter
                    && local.ty == Some(Ty::Known(Type::ResponseStream));
                // Only a direct async-task local has the SQLite task cleanup
                // contract; wrappers and other resource kinds remain affine
                // across suspension under the general E4002 rule.
                let task_owned_sqlite_connection = self.is_async
                    && local.kind != LocalKind::Parameter
                    && local.ty == Some(Ty::Known(Type::SqliteConnection));
                if local.ty == Some(Ty::Known(Type::HttpSession))
                    || task_owned_stream
                    || task_owned_sqlite_connection
                {
                    return None;
                }
                (local.ownership == Ownership::Live)
                    .then(|| (local.name.clone(), local.span.clone(), using))
            })
            .collect::<Vec<_>>();
        for (name, declaration, using) in live {
            let (message, related_message) = if using {
                (
                    format!("using resource `{name}` cannot remain live across `await`"),
                    "using resource declared here",
                )
            } else {
                (
                    format!("resource-bearing value `{name}` cannot remain live across `await`"),
                    "resource declared here",
                )
            };
            let mut diagnostic =
                Diagnostic::error(DiagnosticCode::E4002, message, Some(span.clone()));
            diagnostic.related.push(RelatedDiagnostic {
                span: declaration,
                message: related_message.to_owned(),
            });
            self.diagnostics.push(diagnostic);
        }
    }

    fn reject_ordinary_resources_at_async_loop_header(&mut self, span: &Span) {
        let live = self
            .scopes
            .iter()
            .flat_map(|scope| {
                scope
                    .ordinary_resources
                    .iter()
                    .copied()
                    .map(|id| (id, false))
                    .chain(scope.using_resources.iter().copied().map(|id| (id, true)))
            })
            .filter_map(|(id, using)| {
                let local = self.local(id)?;
                let task_owned_stream = local.kind != LocalKind::Parameter
                    && local.ty == Some(Ty::Known(Type::ResponseStream));
                // Async loop backedges use the same narrow direct-Connection
                // exception as await. Existing using resources retain their
                // cancellation cleanup, except SQLite Statements and
                // Transactions, whose D163/D162 contract forbids checkpoints.
                let task_owned_sqlite_connection = local.kind != LocalKind::Parameter
                    && local.ty == Some(Ty::Known(Type::SqliteConnection));
                let sqlite_child_resource_checkpoint = using
                    && matches!(
                        local.ty,
                        Some(Ty::Known(Type::SqliteStatement | Type::SqliteTransaction))
                    );
                let using_resource_is_cleanup_safe = using && !sqlite_child_resource_checkpoint;
                (local.ownership == Ownership::Live
                    && !task_owned_stream
                    && !task_owned_sqlite_connection
                    && !using_resource_is_cleanup_safe)
                    .then(|| (local.name.clone(), local.span.clone()))
            })
            .collect::<Vec<_>>();
        for (name, declaration) in live {
            let mut diagnostic = Diagnostic::error(
                DiagnosticCode::E4002,
                format!(
                    "resource-bearing value `{name}` cannot remain live across a loop in an async function"
                ),
                Some(span.clone()),
            );
            diagnostic.related.push(RelatedDiagnostic {
                span: declaration,
                message: "resource declared here".to_owned(),
            });
            self.diagnostics.push(diagnostic);
        }
    }

    fn move_task_local(&mut self, id: LocalId, span: &Span) {
        let Some(local) = self.local_mut(id) else {
            self.internal_error("resolved task local is absent from the local table", span);
            return;
        };
        match local.task {
            TaskOwnership::Live => local.task = TaskOwnership::Consumed,
            TaskOwnership::Consumed => {
                let name = local.name.clone();
                self.diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E5002,
                    format!("task `{name}` was already consumed"),
                    Some(span.clone()),
                ));
            }
            TaskOwnership::NotTask | TaskOwnership::Uninitialized => {}
        }
    }

    fn move_local(&mut self, id: LocalId, span: &Span) {
        let Some(local) = self.local_mut(id) else {
            self.internal_error("resolved local is absent from the local table", span);
            return;
        };
        if local.ownership == Ownership::NotResource {
            return;
        }
        let name = local.name.clone();
        if local.kind == LocalKind::Using {
            if !local.consumed_reported {
                local.consumed_reported = true;
                self.diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E4003,
                    format!("`using` resource `{name}` cannot be moved out of its scope"),
                    Some(span.clone()),
                ));
            }
            return;
        }
        match local.ownership {
            Ownership::Live => local.ownership = Ownership::Consumed,
            Ownership::Consumed if !local.consumed_reported => {
                local.consumed_reported = true;
                self.diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E4001,
                    format!("affine resource `{name}` is used after it was consumed"),
                    Some(span.clone()),
                ));
            }
            Ownership::NotResource | Ownership::Uninitialized | Ownership::Consumed => {}
        }
    }

    fn internal_error(&mut self, message: &str, span: &Span) {
        self.diagnostics.push(Diagnostic::error(
            DiagnosticCode::E9001,
            message,
            Some(span.clone()),
        ));
    }
}

fn is_numeric_type(types: &TypeTable, ty: Type) -> bool {
    matches!(
        types.kind(ty),
        TypeKind::Integer { .. } | TypeKind::Float { .. }
    )
}

fn parse_integer_literal(text: &str, ty: Type, types: &TypeTable) -> Option<i128> {
    let normalized = text.replace('_', "");
    match types.kind(ty) {
        TypeKind::Integer { bits, signed: true } => {
            let value = normalized.parse::<i128>().ok()?;
            let min = -(1_i128 << (bits - 1));
            let max = (1_i128 << (bits - 1)) - 1;
            (min <= value && value <= max).then_some(value)
        }
        TypeKind::Integer {
            bits,
            signed: false,
        } => {
            let value = normalized.parse::<u128>().ok()?;
            let max = (1_u128 << bits) - 1;
            (value <= max).then_some(value as i128)
        }
        _ => None,
    }
}

fn parse_negated_integer_literal(text: &str, ty: Type, types: &TypeTable) -> Option<i128> {
    let normalized = text.replace('_', "");
    let magnitude = normalized.parse::<u128>().ok()?;
    match types.kind(ty) {
        TypeKind::Integer { bits, signed: true } => {
            let max_magnitude = 1_u128 << (bits - 1);
            (magnitude <= max_magnitude).then(|| -(magnitude as i128))
        }
        _ => None,
    }
}

fn expression_is_literal_only(expression: &HirExpr) -> bool {
    match &expression.kind {
        HirExprKind::Unit
        | HirExprKind::Bool(_)
        | HirExprKind::Int(_)
        | HirExprKind::Float(_)
        | HirExprKind::String(_) => true,
        HirExprKind::Group(inner) => expression_is_literal_only(inner),
        HirExprKind::Unary(UnaryOp::Negate, operand) => expression_is_literal_only(operand),
        HirExprKind::Binary(_, left, right) => {
            expression_is_literal_only(left) && expression_is_literal_only(right)
        }
        _ => false,
    }
}

fn expression_is_hole(expression: &HirExpr) -> bool {
    match &expression.kind {
        HirExprKind::Hole { .. } => true,
        HirExprKind::Group(inner) => expression_is_hole(inner),
        _ => false,
    }
}

fn wildcard_pattern(span: &Span) -> PatternDraft {
    PatternDraft {
        kind: PatternKindDraft::Wildcard,
        span: span.clone(),
    }
}

fn expand_wildcard_rows(rows: &[Vec<PatternDraft>], rest: &[Type]) -> Vec<Vec<PatternDraft>> {
    let _ = rest;
    rows.iter()
        .filter_map(|row| {
            let first = row.first()?;
            matches!(
                first.kind,
                PatternKindDraft::Wildcard | PatternKindDraft::Binding(_)
            )
            .then(|| row[1..].to_vec())
        })
        .collect()
}

fn expand_constructor_rows(
    rows: &[Vec<PatternDraft>],
    matches: impl Fn(&PatternDraft) -> bool,
    rest: &[Type],
) -> Vec<Vec<PatternDraft>> {
    let _ = rest;
    rows.iter()
        .filter_map(|row| {
            let first = row.first()?;
            matches(first).then(|| row[1..].to_vec())
        })
        .collect()
}

fn pattern_covers(prior: &PatternDraft, current: &PatternDraft) -> bool {
    match (&prior.kind, &current.kind) {
        (PatternKindDraft::Wildcard | PatternKindDraft::Binding(_), _) => true,
        (PatternKindDraft::Bool(left), PatternKindDraft::Bool(right)) => left == right,
        (PatternKindDraft::Int(left), PatternKindDraft::Int(right)) => left == right,
        (PatternKindDraft::Tuple(left), PatternKindDraft::Tuple(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .zip(right)
                    .all(|(left, right)| pattern_covers(left, right))
        }
        (
            PatternKindDraft::Constructor {
                target: left_target,
                payload: left_payload,
            },
            PatternKindDraft::Constructor {
                target: right_target,
                payload: right_payload,
            },
        ) => {
            left_target == right_target
                && left_payload.len() == right_payload.len()
                && left_payload
                    .iter()
                    .zip(right_payload)
                    .all(|(left, right)| pattern_covers(left, right))
        }
        _ => false,
    }
}

fn constant_bool(expression: &HirExpr) -> Option<bool> {
    match &expression.kind {
        HirExprKind::Bool(value) => Some(*value),
        HirExprKind::Group(inner) => constant_bool(inner),
        HirExprKind::Unary(UnaryOp::Not, operand) => constant_bool(operand).map(|value| !value),
        HirExprKind::Binary(BinaryOp::And, left, right) => match constant_bool(left)? {
            false => Some(false),
            true => constant_bool(right),
        },
        HirExprKind::Binary(BinaryOp::Or, left, right) => match constant_bool(left)? {
            true => Some(true),
            false => constant_bool(right),
        },
        HirExprKind::Binary(BinaryOp::Equal, left, right) => {
            Some(constant_bool(left)? == constant_bool(right)?)
        }
        HirExprKind::Binary(BinaryOp::NotEqual, left, right) => {
            Some(constant_bool(left)? != constant_bool(right)?)
        }
        _ => None,
    }
}

fn effect_name(effect: Effect) -> &'static str {
    effect.name()
}

fn statement_span(statement: &HirStmt) -> &Span {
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
        | HirStmt::Invalid { span } => span,
    }
}

fn hir_block_contains_continue(block: &HirBlock) -> bool {
    block.statements.iter().any(|statement| match statement {
        HirStmt::Continue { .. } => true,
        HirStmt::If {
            then_block,
            else_branch,
            ..
        } => {
            hir_block_contains_continue(then_block)
                || else_branch.as_ref().is_some_and(|branch| match branch {
                    scatto_hir::ElseBranch::Block(block) => hir_block_contains_continue(block),
                    scatto_hir::ElseBranch::If(statement) => {
                        hir_statement_contains_continue(statement)
                    }
                })
        }
        HirStmt::While { .. }
        | HirStmt::ForEach { .. }
        | HirStmt::Using { .. }
        | HirStmt::Let { .. }
        | HirStmt::Assign { .. }
        | HirStmt::Return { .. }
        | HirStmt::Break { .. }
        | HirStmt::Expr { .. }
        | HirStmt::Invalid { .. } => false,
    })
}

fn hir_statement_contains_continue(statement: &HirStmt) -> bool {
    match statement {
        HirStmt::Continue { .. } => true,
        HirStmt::If {
            then_block,
            else_branch,
            ..
        } => {
            hir_block_contains_continue(then_block)
                || else_branch.as_ref().is_some_and(|branch| match branch {
                    scatto_hir::ElseBranch::Block(block) => hir_block_contains_continue(block),
                    scatto_hir::ElseBranch::If(statement) => {
                        hir_statement_contains_continue(statement)
                    }
                })
        }
        _ => false,
    }
}

struct BlockDraftResult {
    block: BlockDraft,
    flow: Flow,
}

struct StatementResult {
    statement: StmtDraft,
    flow: Flow,
}

struct BlockDraft {
    statements: Vec<StmtDraft>,
    span: Span,
}

struct ExprDraft {
    kind: ExprKindDraft,
    ty: Ty,
    span: Span,
}

enum ExprKindDraft {
    Unit,
    Bool(bool),
    Int(i128, Type),
    Float(f64, Type),
    String(String),
    Hole(Ty),
    Local(LocalId, Ty),
    Group(Box<ExprDraft>),
    Tuple(Vec<ExprDraft>),
    Struct {
        declaration: NominalTypeId,
        fields: Vec<FieldDraft>,
        ty: Ty,
    },
    Field {
        base: Box<ExprDraft>,
        index: u32,
        ty: Ty,
    },
    DistinctValue {
        base: Box<ExprDraft>,
        ty: Ty,
    },
    TupleField {
        base: Box<ExprDraft>,
        index: u32,
        ty: Ty,
    },
    Constructor {
        target: Constructor,
        arguments: Vec<ExprDraft>,
        ty: Ty,
    },
    ServerRun {
        server: Box<ExprDraft>,
        handler: FunctionId,
        ty: Ty,
    },
    Call {
        target: CallTarget,
        arguments: Vec<ExprDraft>,
        return_type: Ty,
    },
    TaskIntrinsic {
        intrinsic: BuiltinFunction,
        arguments: Vec<ExprDraft>,
        ty: Ty,
    },
    TimeSleep {
        delay: Box<ExprDraft>,
        ty: Ty,
    },
    Await {
        operand: Box<ExprDraft>,
        ty: Ty,
    },
    Try {
        operand: Box<ExprDraft>,
        ty: Ty,
    },
    Match {
        scrutinee: Box<ExprDraft>,
        arms: Vec<ArmDraft>,
        ty: Ty,
    },
    Unary(UnaryOp, Box<ExprDraft>),
    Binary(BinaryOp, Box<ExprDraft>, Box<ExprDraft>),
    Invalid,
}

struct FieldDraft {
    name: String,
    index: u32,
    value: ExprDraft,
    span: Span,
}

struct ArmDraft {
    pattern: PatternDraft,
    valid: bool,
    value: ExprDraft,
    span: Span,
}

struct CheckedPatternDraft {
    pattern: PatternDraft,
    valid: bool,
}

#[derive(Clone)]
struct PatternDraft {
    kind: PatternKindDraft,
    span: Span,
}

#[derive(Clone)]
enum PatternKindDraft {
    Wildcard,
    Binding(LocalId),
    Bool(bool),
    Int(i128),
    Tuple(Vec<PatternDraft>),
    Constructor {
        target: Constructor,
        payload: Vec<PatternDraft>,
    },
}

enum StmtDraft {
    Using {
        local: Option<LocalId>,
        name: Option<String>,
        ty: Ty,
        value: ExprDraft,
        span: Span,
    },
    Let {
        local: Option<LocalId>,
        name: Option<String>,
        mutable: bool,
        ty: Ty,
        value: ExprDraft,
        span: Span,
    },
    Assign {
        target: Option<LocalId>,
        target_span: Span,
        value: ExprDraft,
        span: Span,
    },
    Return {
        value: Option<ExprDraft>,
        span: Span,
    },
    If {
        condition: ExprDraft,
        then_block: BlockDraft,
        else_branch: Option<ElseDraft>,
        span: Span,
    },
    While {
        condition: ExprDraft,
        body: BlockDraft,
        can_fall_through: bool,
        span: Span,
    },
    ForEach {
        local: LocalId,
        iterable: ExprDraft,
        integer_range: bool,
        element: Type,
        can_advance: bool,
        body: BlockDraft,
        span: Span,
    },
    Break {
        span: Span,
    },
    Continue {
        span: Span,
    },
    Expr {
        expr: ExprDraft,
        span: Span,
    },
    Invalid {
        span: Span,
    },
}

enum ElseDraft {
    Block(BlockDraft),
    If(Box<StmtDraft>),
}

struct CheckedLocalDraft {
    id: LocalId,
    name: String,
    ty: Ty,
    mutable: bool,
    kind: LocalKind,
    span: Span,
    used: bool,
}

struct FunctionDraft {
    id: FunctionId,
    name: String,
    visibility: Visibility,
    is_async: bool,
    return_type: Ty,
    effects: Vec<Effect>,
    actual_effects: Vec<Effect>,
    locals: Vec<CheckedLocalDraft>,
    body: BlockDraft,
    span: Span,
    name_span: Span,
}

struct ModuleDraft {
    id: ModuleId,
    source_path: String,
    path: scatto_hir::ModulePath,
    functions: Vec<FunctionDraft>,
}

struct ProgramDraft {
    modules: Vec<ModuleDraft>,
    types: TypeTable,
    type_declarations: Vec<HirTypeDecl>,
}

impl ProgramDraft {
    fn into_public(self) -> Result<CheckedProgram, Span> {
        let mut modules = Vec::with_capacity(self.modules.len());
        for module in self.modules {
            let mut functions = Vec::with_capacity(module.functions.len());
            for function in module.functions {
                functions.push(function.into_public()?);
            }
            modules.push(CheckedModule {
                id: module.id,
                source_path: module.source_path,
                path: module.path,
                functions,
            });
        }
        Ok(CheckedProgram {
            modules,
            types: self.types,
            type_declarations: self.type_declarations,
        })
    }
}

impl FunctionDraft {
    fn into_public(self) -> Result<CheckedFunction, Span> {
        let mut locals = Vec::with_capacity(self.locals.len());
        let mut parameters = Vec::new();
        for local in self.locals {
            let Some(ty) = local.ty.public() else {
                return Err(local.span.clone());
            };
            if local.kind == LocalKind::Parameter {
                parameters.push(CheckedParameter {
                    local: local.id,
                    name: local.name.clone(),
                    ty,
                    span: local.span.clone(),
                });
            }
            locals.push(CheckedLocal {
                id: local.id,
                name: local.name,
                ty,
                mutable: local.mutable,
                kind: local.kind,
                span: local.span,
                used: local.used,
            });
        }
        let Some(return_type) = self.return_type.public() else {
            return Err(self.name_span);
        };
        Ok(CheckedFunction {
            id: self.id,
            name: self.name,
            visibility: self.visibility,
            signature: CheckedSignature {
                is_async: self.is_async,
                parameters,
                return_type,
                effects: self.effects,
            },
            actual_effects: self.actual_effects,
            locals,
            body: self.body.into_public()?,
            span: self.span,
            name_span: self.name_span,
        })
    }
}

impl BlockDraft {
    fn into_public(self) -> Result<CheckedBlock, Span> {
        let mut statements = Vec::with_capacity(self.statements.len());
        for statement in self.statements {
            statements.push(statement.into_public()?);
        }
        Ok(CheckedBlock {
            statements,
            span: self.span,
        })
    }
}

impl ExprDraft {
    fn into_public(self) -> Result<CheckedExpr, Span> {
        let Some(ty) = self.ty.public() else {
            return Err(self.span);
        };
        let kind = match self.kind {
            ExprKindDraft::Unit => CheckedExprKind::Unit,
            ExprKindDraft::Bool(value) => CheckedExprKind::Bool(value),
            ExprKindDraft::Int(value, _) => CheckedExprKind::Int(value),
            ExprKindDraft::Float(value, _) => CheckedExprKind::Float(value),
            ExprKindDraft::String(value) => CheckedExprKind::String(value),
            ExprKindDraft::Hole(_) => return Err(self.span),
            ExprKindDraft::Local(local, _) => CheckedExprKind::Local(local),
            ExprKindDraft::Group(inner) => CheckedExprKind::Group(Box::new(inner.into_public()?)),
            ExprKindDraft::Tuple(elements) => CheckedExprKind::Tuple(
                elements
                    .into_iter()
                    .map(ExprDraft::into_public)
                    .collect::<Result<_, _>>()?,
            ),
            ExprKindDraft::Struct {
                declaration,
                fields,
                ..
            } => CheckedExprKind::Struct {
                declaration,
                fields: fields
                    .into_iter()
                    .map(FieldDraft::into_public)
                    .collect::<Result<_, _>>()?,
            },
            ExprKindDraft::Field { base, index, .. } => CheckedExprKind::Field {
                base: Box::new(base.into_public()?),
                index,
            },
            ExprKindDraft::DistinctValue { base, .. } => CheckedExprKind::DistinctValue {
                base: Box::new(base.into_public()?),
            },
            ExprKindDraft::TupleField { base, index, .. } => CheckedExprKind::TupleField {
                base: Box::new(base.into_public()?),
                index,
            },
            ExprKindDraft::Constructor {
                target, arguments, ..
            } => CheckedExprKind::Constructor {
                target,
                arguments: arguments
                    .into_iter()
                    .map(ExprDraft::into_public)
                    .collect::<Result<_, _>>()?,
            },
            ExprKindDraft::ServerRun {
                server, handler, ..
            } => CheckedExprKind::ServerRun {
                server: Box::new(server.into_public()?),
                handler,
            },
            ExprKindDraft::Call {
                target, arguments, ..
            } => CheckedExprKind::Call {
                target,
                arguments: arguments
                    .into_iter()
                    .map(ExprDraft::into_public)
                    .collect::<Result<_, _>>()?,
            },
            ExprKindDraft::TaskIntrinsic {
                intrinsic,
                arguments,
                ..
            } => CheckedExprKind::TaskIntrinsic {
                intrinsic,
                arguments: arguments
                    .into_iter()
                    .map(ExprDraft::into_public)
                    .collect::<Result<_, _>>()?,
            },
            ExprKindDraft::TimeSleep { delay, .. } => CheckedExprKind::TimeSleep {
                delay: Box::new(delay.into_public()?),
            },
            ExprKindDraft::Await { operand, .. } => {
                CheckedExprKind::Await(Box::new(operand.into_public()?))
            }
            ExprKindDraft::Try { operand, .. } => {
                CheckedExprKind::Try(Box::new(operand.into_public()?))
            }
            ExprKindDraft::Match {
                scrutinee, arms, ..
            } => CheckedExprKind::Match {
                scrutinee: Box::new(scrutinee.into_public()?),
                arms: arms
                    .into_iter()
                    .map(ArmDraft::into_public)
                    .collect::<Result<_, _>>()?,
            },
            ExprKindDraft::Unary(operator, operand) => {
                CheckedExprKind::Unary(operator, Box::new(operand.into_public()?))
            }
            ExprKindDraft::Binary(operator, left, right) => CheckedExprKind::Binary(
                operator,
                Box::new(left.into_public()?),
                Box::new(right.into_public()?),
            ),
            ExprKindDraft::Invalid => return Err(self.span),
        };
        Ok(CheckedExpr {
            kind,
            ty,
            span: self.span,
        })
    }
}

impl FieldDraft {
    fn into_public(self) -> Result<CheckedFieldInit, Span> {
        Ok(CheckedFieldInit {
            name: self.name,
            index: self.index,
            value: self.value.into_public()?,
            span: self.span,
        })
    }
}

impl ArmDraft {
    fn into_public(self) -> Result<CheckedMatchArm, Span> {
        Ok(CheckedMatchArm {
            pattern: self.pattern.into_public()?,
            value: self.value.into_public()?,
            span: self.span,
        })
    }
}

impl PatternDraft {
    fn into_public(self) -> Result<CheckedPattern, Span> {
        let kind = match self.kind {
            PatternKindDraft::Wildcard => CheckedPatternKind::Wildcard,
            PatternKindDraft::Binding(local) => CheckedPatternKind::Binding(local),
            PatternKindDraft::Bool(value) => CheckedPatternKind::Bool(value),
            PatternKindDraft::Int(value) => CheckedPatternKind::Int(value),
            PatternKindDraft::Tuple(elements) => CheckedPatternKind::Tuple(
                elements
                    .into_iter()
                    .map(PatternDraft::into_public)
                    .collect::<Result<_, _>>()?,
            ),
            PatternKindDraft::Constructor { target, payload } => CheckedPatternKind::Constructor {
                target,
                payload: payload
                    .into_iter()
                    .map(PatternDraft::into_public)
                    .collect::<Result<_, _>>()?,
            },
        };
        Ok(CheckedPattern {
            kind,
            span: self.span,
        })
    }
}

impl StmtDraft {
    fn into_public(self) -> Result<CheckedStmt, Span> {
        match self {
            StmtDraft::Using {
                local,
                name,
                ty,
                value,
                span,
            } => {
                let Some(ty) = ty.public() else {
                    return Err(span);
                };
                Ok(CheckedStmt::Using {
                    local,
                    name,
                    ty,
                    value: value.into_public()?,
                    span,
                })
            }
            StmtDraft::Let {
                local,
                name,
                mutable,
                ty,
                value,
                span,
            } => {
                let Some(ty) = ty.public() else {
                    return Err(span);
                };
                Ok(CheckedStmt::Let {
                    local,
                    name,
                    mutable,
                    ty,
                    value: value.into_public()?,
                    span,
                })
            }
            StmtDraft::Assign {
                target,
                target_span,
                value,
                span,
            } => {
                let Some(target) = target else {
                    return Err(target_span);
                };
                Ok(CheckedStmt::Assign {
                    target,
                    target_span,
                    value: value.into_public()?,
                    span,
                })
            }
            StmtDraft::Return { value, span } => Ok(CheckedStmt::Return {
                value: value.map(ExprDraft::into_public).transpose()?,
                span,
            }),
            StmtDraft::If {
                condition,
                then_block,
                else_branch,
                span,
            } => Ok(CheckedStmt::If {
                condition: condition.into_public()?,
                then_block: then_block.into_public()?,
                else_branch: else_branch.map(ElseDraft::into_public).transpose()?,
                span,
            }),
            StmtDraft::While {
                condition,
                body,
                can_fall_through,
                span,
            } => Ok(CheckedStmt::While {
                condition: condition.into_public()?,
                body: body.into_public()?,
                can_fall_through,
                span,
            }),
            StmtDraft::ForEach {
                local,
                iterable,
                integer_range,
                element,
                can_advance,
                body,
                span,
            } => Ok(CheckedStmt::ForEach {
                local,
                iterable: iterable.into_public()?,
                integer_range,
                element,
                can_advance,
                body: body.into_public()?,
                span,
            }),
            StmtDraft::Break { span } => Ok(CheckedStmt::Break { span }),
            StmtDraft::Continue { span } => Ok(CheckedStmt::Continue { span }),
            StmtDraft::Expr { expr, span } => Ok(CheckedStmt::Expr {
                expr: expr.into_public()?,
                span,
            }),
            StmtDraft::Invalid { span } => Err(span),
        }
    }
}

impl ElseDraft {
    fn into_public(self) -> Result<CheckedElseBranch, Span> {
        match self {
            Self::Block(block) => Ok(CheckedElseBranch::Block(block.into_public()?)),
            Self::If(statement) => Ok(CheckedElseBranch::If(Box::new(statement.into_public()?))),
        }
    }
}

fn function_signature_text(types: &TypeTable, function: &HirFunction) -> String {
    let signature = &function.signature;
    let generics = if signature.type_parameters.is_empty() {
        String::new()
    } else {
        format!(
            "<{}>",
            signature
                .type_parameters
                .iter()
                .map(|parameter| parameter.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let parameters = signature
        .parameters
        .iter()
        .map(|parameter| {
            let ty = parameter
                .ty
                .map(|ty| types.name(ty))
                .unwrap_or_else(|| "<unresolved>".to_owned());
            format!("{}: {ty}", parameter.name)
        })
        .collect::<Vec<_>>()
        .join(", ");
    let return_type = signature
        .return_type
        .map(|ty| types.name(ty))
        .unwrap_or_else(|| "Unit".to_owned());
    let effects = effects_text(&signature.effects);
    let asynchronous = if signature.is_async { "async " } else { "" };
    format!(
        "{asynchronous}fn {}{generics}({parameters}) -> {return_type} {effects}",
        function.name
    )
}

fn constructor_signature_text(
    types: &TypeTable,
    declaration: &HirTypeDecl,
    variant: &HirVariant,
) -> String {
    let payload = variant
        .payload
        .iter()
        .map(|ty| types.name(*ty))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "constructor {}.{}({payload}) -> {}",
        declaration.name, variant.name, declaration.name
    )
}

fn builtin_signature_text(types: &TypeTable, builtin: BuiltinFunction) -> String {
    let parameters = builtin
        .parameter_types()
        .iter()
        .map(|ty| types.name(*ty))
        .collect::<Vec<_>>()
        .join(", ");
    let return_type = types.name(builtin.return_type());
    format!(
        "fn {}.{}({parameters}) -> {return_type} [{}]",
        builtin.module().name(),
        builtin.name(),
        builtin
            .effects()
            .iter()
            .map(|effect| effect.name())
            .collect::<Vec<_>>()
            .join(", ")
    )
}

fn effects_text(effects: &[Effect]) -> String {
    format!(
        "[{}]",
        effects
            .iter()
            .map(|effect| effect.name())
            .collect::<Vec<_>>()
            .join(", ")
    )
}

fn effects_subset(required: &[Effect], allowed: &BTreeSet<Effect>) -> bool {
    required.iter().all(|effect| allowed.contains(effect))
}

fn local_kind_name(kind: LocalKind) -> &'static str {
    match kind {
        LocalKind::Parameter => "parameter",
        LocalKind::Let => "let",
        LocalKind::Using => "using",
    }
}

fn local_state_name(_types: &TypeTable, state: &LocalState) -> String {
    if state.ownership == Ownership::Consumed {
        return "moved".to_owned();
    }
    if state.ownership == Ownership::Uninitialized {
        return "uninitialized".to_owned();
    }
    if state.task == TaskOwnership::Consumed {
        return "task_consumed".to_owned();
    }
    if state.task == TaskOwnership::Uninitialized {
        return "task_uninitialized".to_owned();
    }
    if state.ownership == Ownership::Live {
        return "live_resource".to_owned();
    }
    if state.task == TaskOwnership::Live {
        return "live_task".to_owned();
    }
    "available".to_owned()
}

#[cfg(test)]
mod instantiation_tests {
    use super::*;
    use scatto_hir::ModuleSource;

    fn fixture() -> (Analysis, FunctionId) {
        let analysis = scatto_hir::analyze([ModuleSource::new("src/main.sctt", "")]);
        let template = FunctionId::new(analysis.modules[0].id, 0);
        (analysis, template)
    }

    #[test]
    fn total_instantiation_budget_reports_e2020() {
        let (analysis, template) = fixture();
        let mut instantiations = Instantiations::new(&analysis);
        instantiations.total = MAX_TOTAL_INSTANCES;
        let mut diagnostics = DiagnosticSink::default();
        let span = Span::new("src/main.sctt", 0, 0).expect("valid fixture span");

        assert!(
            instantiations
                .request(
                    template,
                    vec![Type::U8],
                    &TypeTable::default(),
                    &[],
                    &span,
                    &mut diagnostics,
                )
                .is_none()
        );
        assert_eq!(diagnostics.items.len(), 1);
        assert_eq!(diagnostics.items[0].code, DiagnosticCode::E2020);
    }

    #[test]
    fn instantiation_depth_budget_reports_e2020() {
        let (analysis, template) = fixture();
        let mut instantiations = Instantiations::new(&analysis);
        let stack = (0..MAX_INSTANTIATION_DEPTH)
            .map(|index| InstantiationFrame {
                template: FunctionId::new(template.module(), index as u32 + 1),
                arguments: vec![Type::U8],
                span: Span::new("src/main.sctt", 0, 0).expect("valid fixture span"),
            })
            .collect::<Vec<_>>();
        let mut diagnostics = DiagnosticSink::default();
        let span = Span::new("src/main.sctt", 0, 0).expect("valid fixture span");

        assert!(
            instantiations
                .request(
                    template,
                    vec![Type::U8],
                    &TypeTable::default(),
                    &stack,
                    &span,
                    &mut diagnostics,
                )
                .is_none()
        );
        assert_eq!(diagnostics.items.len(), 1);
        assert_eq!(diagnostics.items[0].code, DiagnosticCode::E2020);
    }
}
