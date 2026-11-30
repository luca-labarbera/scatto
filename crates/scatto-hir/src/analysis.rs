use std::collections::{BTreeMap, BTreeSet};

use crate::ModulePath;
use crate::NominalTypeId;
use crate::lower::{self, ModuleBuild};
use crate::model::AnalysisOptions;
use crate::model::{
    Analysis, AnalysisStats, FunctionId, HirBlock, HirField, HirFunction, HirImport, HirModule,
    HirTypeDecl, HirVariant, ModuleSource, ModuleTarget, ParsedModuleSource, Visibility,
};
use crate::resolver;
use crate::types::TypeTable;
use scatto_diagnostics::{Diagnostic, DiagnosticCode, RelatedDiagnostic, Severity, Span};

#[derive(Debug, Clone)]
pub(crate) struct ModuleLookup {
    pub(crate) path: ModulePath,
    pub(crate) source_path: String,
    pub(crate) imports: Vec<HirImport>,
    pub(crate) function_map: BTreeMap<String, FunctionInfo>,
    pub(crate) type_map: BTreeMap<String, TypeInfo>,
}

impl ModuleLookup {
    pub(crate) fn import(&self, alias: &str) -> Option<&HirImport> {
        self.imports.iter().find(|import| import.alias == alias)
    }
}

#[derive(Debug, Clone)]
pub(crate) struct FunctionInfo {
    pub(crate) id: FunctionId,
    pub(crate) name: String,
    pub(crate) visibility: Visibility,
    pub(crate) name_span: Span,
}

#[derive(Debug, Clone)]
pub(crate) struct TypeInfo {
    pub(crate) id: NominalTypeId,
    pub(crate) kind: crate::TypeDeclKind,
    pub(crate) visibility: Visibility,
    pub(crate) name_span: Span,
    pub(crate) type_parameter_count: usize,
    pub(crate) variants: BTreeMap<String, u32>,
    pub(crate) alias_type: Option<crate::Type>,
    pub(crate) has_refinement: bool,
}

pub fn analyze(sources: impl IntoIterator<Item = ModuleSource>) -> Analysis {
    analyze_with_options(sources, AnalysisOptions::default())
}

pub fn analyze_with_options(
    sources: impl IntoIterator<Item = ModuleSource>,
    options: AnalysisOptions,
) -> Analysis {
    let mut syntax_parses = 0;
    let inputs = sources
        .into_iter()
        .map(|source| {
            syntax_parses += 1;
            ParsedModuleSource::from_source(source)
        })
        .collect::<Vec<_>>();
    analyze_parsed_impl(inputs, options, AnalysisStats { syntax_parses })
}

pub fn analyze_parsed(sources: impl IntoIterator<Item = ParsedModuleSource>) -> Analysis {
    analyze_parsed_with_options(sources, AnalysisOptions::default())
}

pub fn analyze_parsed_with_options(
    sources: impl IntoIterator<Item = ParsedModuleSource>,
    options: AnalysisOptions,
) -> Analysis {
    analyze_parsed_impl(sources, options, AnalysisStats::default())
}

fn analyze_parsed_impl(
    sources: impl IntoIterator<Item = ParsedModuleSource>,
    options: AnalysisOptions,
    stats: AnalysisStats,
) -> Analysis {
    let mut diagnostics = Vec::new();
    let mut types = TypeTable::default();
    let mut inputs: Vec<ParsedModuleSource> = sources.into_iter().collect();
    inputs.sort_by(|left, right| left.path().cmp(right.path()));

    let mut seen_source_paths = BTreeMap::<String, String>::new();
    let mut seen_module_paths = BTreeMap::<ModulePath, String>::new();
    let mut module_specs = Vec::new();

    for input in inputs {
        if let Some(first) = seen_source_paths.get(input.path()) {
            diagnostics.push(duplicate_declaration(
                format!("duplicate source module path `{}`", input.path()),
                Span::new(input.path(), 0, 0).ok(),
                Span::new(first, 0, 0).ok(),
                "first declaration is here",
            ));
            continue;
        }
        seen_source_paths.insert(input.path().to_owned(), input.path().to_owned());

        let module_path = match ModulePath::from_source_path(input.path()) {
            Ok(path) => path,
            Err(error) => {
                diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E1001,
                    format!("invalid source module: {error}"),
                    None,
                ));
                continue;
            }
        };
        if let Some(first) = seen_module_paths.get(&module_path) {
            diagnostics.push(duplicate_declaration(
                format!("duplicate module path `{module_path}`"),
                Span::new(input.path(), 0, 0).ok(),
                Span::new(first, 0, 0).ok(),
                "first module with this path is here",
            ));
            continue;
        }
        seen_module_paths.insert(module_path.clone(), input.path().to_owned());

        let parsed = input.parse();
        for diagnostic in parsed.diagnostics() {
            match diagnostic.to_diagnostic(input.path()) {
                Ok(diagnostic) => diagnostics.push(diagnostic),
                Err(_) => diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E1001,
                    "source path cannot be represented in a diagnostic span",
                    None,
                )),
            }
        }
        module_specs.push((
            input.path().to_owned(),
            module_path,
            parsed.syntax(),
            !parsed.has_errors(),
        ));
    }

    let mut modules: Vec<ModuleBuild> = module_specs
        .into_iter()
        .enumerate()
        .map(
            |(index, (source_path, path, syntax, parse_ok))| ModuleBuild {
                id: crate::ModuleId::from_raw(index as u32),
                source_path,
                path,
                syntax,
                parse_ok,
                imports: Vec::new(),
                types: Vec::new(),
                functions: Vec::new(),
            },
        )
        .collect();
    let module_map: BTreeMap<ModulePath, crate::ModuleId> = modules
        .iter()
        .map(|module| (module.path.clone(), module.id))
        .collect();

    for module in &mut modules {
        if module.parse_ok {
            lower::lower_module(module, &module_map, options, &mut types, &mut diagnostics);
        }
    }

    let lookups: Vec<ModuleLookup> = build_lookups(&modules);
    report_import_cycles(&lookups, &mut diagnostics);
    resolve_aliases(&mut modules, &mut types, &mut diagnostics);
    let lookups = build_lookups(&modules);
    lower::resolve_module_types(&mut modules, &lookups, &mut types, &mut diagnostics);
    resolver::resolve_bodies(&mut modules, &lookups, &mut types, &mut diagnostics);
    sort_diagnostics(&mut diagnostics);

    let modules = modules
        .into_iter()
        .map(|module| HirModule {
            id: module.id,
            source_path: module.source_path,
            path: module.path,
            imports: module.imports,
            types: module
                .types
                .into_iter()
                .map(|declaration| HirTypeDecl {
                    id: declaration.id,
                    name: declaration.name,
                    visibility: declaration.visibility,
                    type_parameters: declaration
                        .type_parameters
                        .into_iter()
                        .enumerate()
                        .map(|(index, parameter)| crate::TypeParameter {
                            id: crate::TypeParamId::new(
                                crate::TypeParamOwner::Declaration(declaration.id),
                                index as u16,
                            ),
                            name: parameter.name,
                            ty: parameter.ty,
                            span: parameter.span,
                        })
                        .collect(),
                    kind: declaration.kind,
                    underlying_type: declaration.underlying_type,
                    refinement: declaration.refinement,
                    fields: declaration
                        .fields
                        .into_iter()
                        .map(|field| HirField {
                            name: field.name,
                            visibility: field.visibility,
                            ty: field.ty.unwrap_or(crate::Type::Error),
                            span: field.span,
                            name_span: field.name_span,
                        })
                        .collect(),
                    variants: declaration
                        .variants
                        .into_iter()
                        .map(|variant| HirVariant {
                            name: variant.name,
                            payload: variant.payload,
                            span: variant.span,
                            name_span: variant.name_span,
                        })
                        .collect(),
                    span: declaration.span,
                    name_span: declaration.name_span,
                })
                .collect(),
            functions: module
                .functions
                .into_iter()
                .map(|function| {
                    let signature = function.signature();
                    let fallback_span = function.span.clone();
                    HirFunction {
                        id: function.id,
                        name: function.name,
                        visibility: function.visibility,
                        signature,
                        locals: function.locals,
                        body: function.body.unwrap_or(HirBlock {
                            statements: Vec::new(),
                            span: fallback_span,
                        }),
                        span: function.span,
                        name_span: function.name_span,
                    }
                })
                .collect(),
        })
        .collect();

    Analysis {
        modules,
        types,
        diagnostics,
        stats,
    }
}

fn build_lookup(module: &ModuleBuild) -> ModuleLookup {
    let mut function_map = BTreeMap::new();
    for function in &module.functions {
        let info = FunctionInfo {
            id: function.id,
            name: function.name.clone(),
            visibility: function.visibility,
            name_span: function.name_span.clone(),
        };
        function_map.insert(function.name.clone(), info.clone());
    }
    let mut type_map = BTreeMap::new();
    for declaration in &module.types {
        let variants = declaration
            .variants
            .iter()
            .enumerate()
            .map(|(index, variant)| (variant.name.clone(), index as u32))
            .collect();
        type_map.insert(
            declaration.name.clone(),
            TypeInfo {
                id: declaration.id,
                kind: declaration.kind,
                visibility: declaration.visibility,
                name_span: declaration.name_span.clone(),
                type_parameter_count: declaration.type_parameters.len(),
                variants,
                alias_type: declaration.underlying_type,
                has_refinement: declaration.refinement.is_some(),
            },
        );
    }
    ModuleLookup {
        path: module.path.clone(),
        source_path: module.source_path.clone(),
        imports: module.imports.clone(),
        function_map,
        type_map,
    }
}

fn build_lookups(modules: &[ModuleBuild]) -> Vec<ModuleLookup> {
    modules.iter().map(build_lookup).collect()
}

fn resolve_aliases(
    modules: &mut [ModuleBuild],
    types: &mut TypeTable,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let alias_count = modules
        .iter()
        .flat_map(|module| &module.types)
        .filter(|declaration| declaration.kind == crate::TypeDeclKind::Alias)
        .count();
    let mut lookups = build_lookups(modules);
    for _ in 0..=alias_count {
        let mut progress = false;
        for module in modules.iter_mut() {
            let module_path = module.source_path.clone();
            let module_id = module.id;
            for declaration in &mut module.types {
                if declaration.kind != crate::TypeDeclKind::Alias
                    || declaration.underlying_type.is_some()
                {
                    continue;
                }
                let Some(node) = declaration.underlying_type_node.clone() else {
                    continue;
                };
                let mut scratch = Vec::new();
                if let Some(ty) = lower::resolve_type_ref(
                    &module_path,
                    module_id,
                    &lookups,
                    types,
                    &node,
                    &BTreeMap::<String, crate::Type>::new(),
                    &mut scratch,
                ) {
                    declaration.underlying_type = Some(ty);
                    progress = true;
                }
            }
        }
        if !progress {
            break;
        }
        lookups = build_lookups(modules);
    }
    for module in modules.iter() {
        let module_path = module.source_path.clone();
        let module_id = module.id;
        for declaration in &module.types {
            if declaration.kind != crate::TypeDeclKind::Alias
                || declaration.underlying_type.is_some()
            {
                continue;
            }
            let Some(node) = &declaration.underlying_type_node else {
                continue;
            };
            let mut scratch = Vec::new();
            let resolved = lower::resolve_type_ref(
                &module_path,
                module_id,
                &lookups,
                types,
                node,
                &BTreeMap::<String, crate::Type>::new(),
                &mut scratch,
            );
            if resolved.is_none() && scratch.is_empty() {
                diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E0003,
                    "type alias is cyclic or unresolved",
                    Some(declaration.name_span.clone()),
                ));
            } else {
                diagnostics.extend(scratch);
            }
        }
    }
}

fn report_import_cycles(lookups: &[ModuleLookup], diagnostics: &mut Vec<Diagnostic>) {
    let edges = module_edges(lookups);
    let mut edge_set = BTreeSet::new();
    for (source, targets) in edges.iter().enumerate() {
        for &target in targets {
            edge_set.insert((source, target as usize));
        }
    }

    let reverse = reverse_edges(&edges);
    let order = finishing_order(&edges);
    let mut visited = vec![false; lookups.len()];
    let mut components = Vec::new();
    for &start in order.iter().rev() {
        if visited[start] {
            continue;
        }
        let mut stack = vec![start];
        visited[start] = true;
        let mut component = Vec::new();
        while let Some(node) = stack.pop() {
            component.push(node);
            for &next in &reverse[node] {
                if !visited[next as usize] {
                    visited[next as usize] = true;
                    stack.push(next as usize);
                }
            }
        }
        component.sort_unstable();
        let cyclic = component.len() > 1
            || component
                .first()
                .is_some_and(|node| edge_set.contains(&(*node, *node)));
        if cyclic {
            components.push(component);
        }
    }

    for component in components {
        let members: BTreeSet<usize> = component.iter().copied().collect();
        let mut names: Vec<String> = component
            .iter()
            .map(|&index| lookups[index].path.to_string())
            .collect();
        names.sort();
        let message = format!("module import cycle: {}", names.join(", "));
        for &index in &component {
            let span = lookups[index]
                .imports
                .iter()
                .find_map(|import| match import.target {
                    Some(ModuleTarget::Source(target))
                        if members.contains(&(target.as_u32() as usize)) =>
                    {
                        Some(import.path_span.clone())
                    }
                    _ => None,
                })
                .or_else(|| Span::new(&lookups[index].source_path, 0, 0).ok());
            if let Some(span) = span {
                diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E1004,
                    message.clone(),
                    Some(span),
                ));
            }
        }
    }
}

fn module_edges(lookups: &[ModuleLookup]) -> Vec<Vec<u32>> {
    lookups
        .iter()
        .map(|lookup| {
            let targets: BTreeSet<u32> = lookup
                .imports
                .iter()
                .filter_map(|import| match import.target {
                    Some(ModuleTarget::Source(target)) => Some(target.as_u32()),
                    _ => None,
                })
                .collect();
            targets.into_iter().collect()
        })
        .collect()
}

fn reverse_edges(edges: &[Vec<u32>]) -> Vec<Vec<u32>> {
    let mut reverse = vec![Vec::new(); edges.len()];
    for (source, targets) in edges.iter().enumerate() {
        for &target in targets {
            reverse[target as usize].push(source as u32);
        }
    }
    reverse
}

fn finishing_order(edges: &[Vec<u32>]) -> Vec<usize> {
    let mut visited = vec![false; edges.len()];
    let mut order = Vec::with_capacity(edges.len());
    for start in 0..edges.len() {
        if visited[start] {
            continue;
        }
        visited[start] = true;
        let mut stack = vec![(start, 0usize)];
        while let Some((node, next_index)) = stack.last_mut() {
            if let Some(&next) = edges[*node].get(*next_index) {
                *next_index += 1;
                if !visited[next as usize] {
                    visited[next as usize] = true;
                    stack.push((next as usize, 0));
                }
            } else {
                order.push(*node);
                stack.pop();
            }
        }
    }
    order
}

fn duplicate_declaration(
    message: String,
    primary: Option<Span>,
    related: Option<Span>,
    related_message: &str,
) -> Diagnostic {
    Diagnostic {
        code: DiagnosticCode::E1002,
        severity: Severity::Error,
        message,
        primary,
        expected: None,
        actual: None,
        related: related
            .map(|span| RelatedDiagnostic {
                span,
                message: related_message.to_owned(),
            })
            .into_iter()
            .collect(),
        fixes: Vec::new(),
    }
}

fn sort_diagnostics(diagnostics: &mut [Diagnostic]) {
    diagnostics.sort_by(|left, right| diagnostic_key(left).cmp(&diagnostic_key(right)));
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
