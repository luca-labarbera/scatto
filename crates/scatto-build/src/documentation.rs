use std::collections::{BTreeMap, BTreeSet};
use std::io;

use scatto_diagnostics::DiagnosticReport;
use scatto_hir::{Analysis, HirFunction, HirModule, HirTypeDecl, Type, TypeDeclKind, Visibility};
use scatto_package::PackageId;
use scatto_syntax::{SyntaxKind, lex};
use scatto_types::check;

use crate::Project;
use crate::error::ProjectError;
use crate::packages::PackageCacheMode;
use crate::project::LoadedAnalysis;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentationOutput {
    report: DiagnosticReport,
    api: Option<PublicApi>,
    dependency_apis: Vec<DependencyApi>,
}

impl DocumentationOutput {
    pub fn report(&self) -> &DiagnosticReport {
        &self.report
    }

    pub fn api(&self) -> Option<&PublicApi> {
        self.api.as_ref()
    }

    pub fn into_apis(self) -> Option<(PublicApi, Vec<DependencyApi>)> {
        self.api.map(|api| (api, self.dependency_apis))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicApi {
    pub package: String,
    pub version: String,
    pub edition: String,
    pub revision: String,
    pub modules: Vec<PublicModule>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyApi {
    pub package: PackageId,
    pub version: String,
    pub modules: Vec<PublicModule>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicModule {
    pub path: String,
    pub source_path: String,
    pub functions: Vec<PublicFunction>,
    pub types: Vec<PublicType>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicFunction {
    pub id: String,
    pub name: String,
    pub signature: String,
    pub is_async: bool,
    pub type_parameters: Vec<String>,
    pub parameters: Vec<PublicParameter>,
    pub return_type: String,
    pub effects: Vec<String>,
    pub contains_resource: bool,
    pub docs: Option<String>,
    pub source_path: String,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicParameter {
    pub name: String,
    pub ty: String,
    pub contains_resource: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicType {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub signature: String,
    pub type_parameters: Vec<String>,
    pub fields: Vec<PublicField>,
    pub private_fields_omitted: usize,
    pub variants: Vec<PublicVariant>,
    pub docs: Option<String>,
    pub source_path: String,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicField {
    pub name: String,
    pub ty: String,
    pub docs: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicVariant {
    pub name: String,
    pub payload: Vec<String>,
    pub docs: Option<String>,
}

impl Project {
    pub fn documentation(&self) -> Result<DocumentationOutput, ProjectError> {
        self.collect_documentation(false)
    }

    pub fn workspace_documentation(&self) -> Result<DocumentationOutput, ProjectError> {
        self.collect_documentation(true)
    }

    fn collect_documentation(
        &self,
        include_dependencies: bool,
    ) -> Result<DocumentationOutput, ProjectError> {
        let loaded = self.load_analysis(false, PackageCacheMode::ReadOnly)?;
        let report = diagnostic_report(self, &loaded)?;
        let (api, dependency_apis) = if report.success() {
            let (api, dependencies) = build_apis(self, &loaded, include_dependencies);
            (Some(api), dependencies)
        } else {
            (None, Vec::new())
        };
        Ok(DocumentationOutput {
            report,
            api,
            dependency_apis,
        })
    }
}

fn diagnostic_report(
    project: &Project,
    loaded: &LoadedAnalysis,
) -> Result<DiagnosticReport, ProjectError> {
    let checked = check(&loaded.analysis);
    DiagnosticReport::new(loaded.revision.clone(), checked.diagnostics).map_err(|error| {
        ProjectError::Io {
            operation: "create documentation diagnostic report",
            path: project.root().to_path_buf(),
            source: io::Error::other(error.to_string()),
        }
    })
}

fn build_apis(
    project: &Project,
    loaded: &LoadedAnalysis,
    include_dependencies: bool,
) -> (PublicApi, Vec<DependencyApi>) {
    let package = project.manifest().package();
    let local_paths = loaded
        .local_paths
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    let source_text = loaded
        .sources
        .iter()
        .map(|source| (source.path(), source.text()))
        .collect::<BTreeMap<_, _>>();
    let mut dependencies = BTreeMap::new();
    if include_dependencies && let Some(lock) = &loaded.dependency_lock {
        for dependency in lock.packages() {
            dependencies.insert(
                dependency.alias(),
                DependencyApi {
                    package: dependency.package().clone(),
                    version: dependency.version().to_string(),
                    modules: Vec::new(),
                },
            );
        }
    }

    let mut modules = Vec::new();
    for module in &loaded.analysis.modules {
        let path = module.source_path.as_str();
        let text = source_text.get(path).copied().unwrap_or_default();
        if local_paths.contains(path) {
            modules.push(public_module(
                package.name(),
                &loaded.analysis,
                module,
                text,
            ));
        } else if let Some(alias) = module.path.segments().first()
            && let Some(dependency) = dependencies.get_mut(alias.as_str())
        {
            dependency
                .modules
                .push(public_module(alias, &loaded.analysis, module, text));
        }
    }
    sort_modules(&mut modules);
    for dependency in dependencies.values_mut() {
        sort_modules(&mut dependency.modules);
    }
    (
        PublicApi {
            package: package.name().to_owned(),
            version: package.version().to_owned(),
            edition: package.edition().to_owned(),
            revision: loaded.revision.clone(),
            modules,
        },
        dependencies.into_values().collect(),
    )
}

fn sort_modules(modules: &mut [PublicModule]) {
    modules.sort_by(|left, right| {
        left.path
            .cmp(&right.path)
            .then_with(|| left.source_path.cmp(&right.source_path))
    });
}

fn public_module(
    package: &str,
    analysis: &Analysis,
    module: &HirModule,
    text: &str,
) -> PublicModule {
    let path = module.path.to_string();
    let source_path = &module.source_path;
    let docs = documentation_map(text);
    let mut functions = module
        .functions
        .iter()
        .filter(|function| function.visibility == Visibility::Public)
        .map(|function| {
            public_function(package, analysis, &path, source_path, text, function, &docs)
        })
        .collect::<Vec<_>>();
    functions.sort_by(|left, right| left.name.cmp(&right.name));
    let mut types = module
        .types
        .iter()
        .filter(|declaration| declaration.visibility == Visibility::Public)
        .map(|declaration| {
            public_type(
                package,
                analysis,
                &path,
                source_path,
                text,
                declaration,
                &docs,
            )
        })
        .collect::<Vec<_>>();
    types.sort_by(|left, right| left.name.cmp(&right.name));
    PublicModule {
        path,
        source_path: source_path.clone(),
        functions,
        types,
    }
}

fn public_function(
    package: &str,
    analysis: &Analysis,
    module: &str,
    source_path: &str,
    source: &str,
    function: &HirFunction,
    docs: &BTreeMap<usize, String>,
) -> PublicFunction {
    let type_parameters = function
        .signature
        .type_parameters
        .iter()
        .map(|parameter| parameter.name.clone())
        .collect::<Vec<_>>();

    let parameters = function
        .signature
        .parameters
        .iter()
        .map(|parameter| {
            let ty = parameter.ty.unwrap_or(Type::Error);
            PublicParameter {
                name: parameter.name.clone(),
                ty: analysis.types.name(ty),
                contains_resource: analysis.types.contains_resource(ty),
            }
        })
        .collect::<Vec<_>>();

    let return_type = function
        .signature
        .return_type
        .map(|ty| analysis.types.name(ty))
        .unwrap_or_else(|| "<unresolved>".to_owned());
    let effects = function
        .signature
        .effects
        .iter()
        .map(|effect| effect.name().to_owned())
        .collect::<Vec<_>>();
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
    let signature = render_function_signature(
        &function.name,
        function.signature.is_async,
        &type_parameters,
        &parameters,
        &return_type,
        &effects,
    );
    PublicFunction {
        id: module_id(package, module, "fn", &function.name),
        name: function.name.clone(),
        signature,
        is_async: function.signature.is_async,
        type_parameters,
        parameters,
        return_type,
        effects,
        contains_resource,
        docs: docs.get(&function.span.start_byte()).cloned(),
        source_path: source_path.to_owned(),
        line: line_number(source, function.span.start_byte()),
    }
}

fn public_type(
    package: &str,
    analysis: &Analysis,
    module: &str,
    source_path: &str,
    source: &str,
    declaration: &HirTypeDecl,
    docs: &BTreeMap<usize, String>,
) -> PublicType {
    let type_parameters = declaration
        .type_parameters
        .iter()
        .map(|parameter| parameter.name.clone())
        .collect::<Vec<_>>();
    let fields = declaration
        .fields
        .iter()
        .filter(|field| field.visibility == Visibility::Public)
        .map(|field| PublicField {
            name: field.name.clone(),
            ty: analysis.types.name(field.ty),
            docs: docs.get(&field.span.start_byte()).cloned(),
        })
        .collect::<Vec<_>>();
    let variants = declaration
        .variants
        .iter()
        .map(|variant| PublicVariant {
            name: variant.name.clone(),
            payload: variant
                .payload
                .iter()
                .map(|ty| analysis.types.name(*ty))
                .collect(),
            docs: docs.get(&variant.span.start_byte()).cloned(),
        })
        .collect::<Vec<_>>();
    PublicType {
        id: module_id(
            package,
            module,
            type_kind(declaration.kind),
            &declaration.name,
        ),
        name: declaration.name.clone(),
        kind: type_kind(declaration.kind).to_owned(),
        signature: render_type_signature(
            declaration.kind,
            &declaration.name,
            &type_parameters,
            declaration
                .underlying_type
                .map(|ty| analysis.types.name(ty)),
        ),
        type_parameters,
        private_fields_omitted: declaration.fields.len() - fields.len(),
        fields,
        variants,
        docs: docs.get(&declaration.span.start_byte()).cloned(),
        source_path: source_path.to_owned(),
        line: line_number(source, declaration.span.start_byte()),
    }
}

fn render_function_signature(
    name: &str,
    is_async: bool,
    type_parameters: &[String],
    parameters: &[PublicParameter],
    return_type: &str,
    effects: &[String],
) -> String {
    let mut signature = String::from("pub ");
    if is_async {
        signature.push_str("async ");
    }
    signature.push_str("fn ");
    signature.push_str(name);
    if !type_parameters.is_empty() {
        signature.push('<');
        signature.push_str(&type_parameters.join(", "));
        signature.push('>');
    }
    signature.push('(');
    signature.push_str(
        &parameters
            .iter()
            .map(|parameter| format!("{}: {}", parameter.name, parameter.ty))
            .collect::<Vec<_>>()
            .join(", "),
    );
    signature.push_str(") -> ");
    signature.push_str(return_type);
    if !effects.is_empty() {
        signature.push_str(" effects [");
        signature.push_str(&effects.join(", "));
        signature.push(']');
    }
    signature
}

fn render_type_signature(
    kind: TypeDeclKind,
    name: &str,
    type_parameters: &[String],
    underlying_type: Option<String>,
) -> String {
    let mut signature = if kind == TypeDeclKind::Distinct {
        format!(
            "pub type {name} = distinct {}",
            underlying_type.unwrap_or_else(|| "<unresolved>".to_owned())
        )
    } else if kind == TypeDeclKind::Alias {
        format!(
            "pub type {name} = {}",
            underlying_type.unwrap_or_else(|| "<unresolved>".to_owned())
        )
    } else {
        format!("pub {} {name}", type_kind(kind))
    };
    if !type_parameters.is_empty() {
        signature.push('<');
        signature.push_str(&type_parameters.join(", "));
        signature.push('>');
    }
    signature
}

fn module_id(package: &str, module: &str, kind: &str, name: &str) -> String {
    format!("{package}::{module}::{kind}::{name}")
}

fn type_kind(kind: TypeDeclKind) -> &'static str {
    match kind {
        TypeDeclKind::Struct => "struct",
        TypeDeclKind::Enum => "enum",
        TypeDeclKind::Distinct => "distinct",
        TypeDeclKind::Alias => "alias",
    }
}

fn line_number(source: &str, offset: usize) -> usize {
    1 + source
        .as_bytes()
        .iter()
        .take(offset.min(source.len()))
        .filter(|byte| **byte == b'\n')
        .count()
}

pub(crate) fn documentation_map(source: &str) -> BTreeMap<usize, String> {
    let tokens = lex(source).tokens;
    let mut result = BTreeMap::new();
    let mut index = 0;
    while index < tokens.len() {
        if tokens[index].kind != SyntaxKind::DOC_COMMENT {
            index += 1;
            continue;
        }
        let mut lines = Vec::new();
        let mut cursor = index;
        loop {
            if cursor >= tokens.len() {
                break;
            }
            match tokens[cursor].kind {
                SyntaxKind::DOC_COMMENT => {
                    let text = &source[tokens[cursor].range.start()..tokens[cursor].range.end()];
                    lines.push(
                        text.strip_prefix("///")
                            .unwrap_or(text)
                            .strip_prefix(' ')
                            .unwrap_or_else(|| text.strip_prefix("///").unwrap_or(text))
                            .trim_end()
                            .to_owned(),
                    );
                    cursor += 1;
                }
                SyntaxKind::WHITESPACE => cursor += 1,
                SyntaxKind::NEWLINE => {
                    let mut lookahead = cursor + 1;
                    while tokens
                        .get(lookahead)
                        .is_some_and(|token| token.kind == SyntaxKind::WHITESPACE)
                    {
                        lookahead += 1;
                    }
                    if tokens
                        .get(lookahead)
                        .is_some_and(|token| token.kind == SyntaxKind::NEWLINE)
                    {
                        cursor = lookahead;
                        break;
                    }
                    if tokens
                        .get(lookahead)
                        .is_some_and(|token| token.kind == SyntaxKind::DOC_COMMENT)
                    {
                        cursor = lookahead;
                        continue;
                    }
                    cursor = lookahead;
                    break;
                }
                _ => break,
            }
        }
        let next = cursor;
        if next < tokens.len()
            && tokens[next].kind != SyntaxKind::DOC_COMMENT
            && !matches!(
                tokens[next].kind,
                SyntaxKind::WHITESPACE | SyntaxKind::NEWLINE | SyntaxKind::EOF
            )
        {
            let docs = normalize_doc_lines(lines);
            if !docs.is_empty() {
                result.insert(tokens[next].range.start(), docs);
            }
        }
        index = if next > index { next } else { index + 1 };
    }
    result
}

fn normalize_doc_lines(mut lines: Vec<String>) -> String {
    while lines.first().is_some_and(String::is_empty) {
        lines.remove(0);
    }
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doc_comments_attach_to_the_immediately_following_declaration() {
        let source = "/// First line\n/// Second line\npub fn value() -> Int {\n    /// inner\n    return 1\n}\n\n///Struct docs\npub struct Item {\n    /// field docs\n    pub value: Int,\n}\n";
        let docs = documentation_map(source);
        assert_eq!(
            docs.get(&source.find("pub fn").unwrap()),
            Some(&"First line\nSecond line".to_owned())
        );
        assert_eq!(
            docs.get(&source.find("pub struct").unwrap()),
            Some(&"Struct docs".to_owned())
        );
        assert_eq!(
            docs.get(&source.find("pub value:").unwrap()),
            Some(&"field docs".to_owned())
        );
    }

    #[test]
    fn blank_line_detaches_docs_and_plain_comments_break_the_block() {
        let source = "/// detached\n\npub fn first() -> Int {\n    return 1\n}\n\n/// attached\n// ordinary\npub fn second() -> Int {\n    return 2\n}\n";
        let docs = documentation_map(source);
        assert!(!docs.contains_key(&source.find("pub fn first").unwrap()));
        assert!(!docs.contains_key(&source.find("pub fn second").unwrap()));
    }

    #[test]
    fn transparent_alias_signature_uses_the_target_type() {
        assert_eq!(
            render_type_signature(TypeDeclKind::Alias, "UserId", &[], Some("I64".to_owned())),
            "pub type UserId = I64"
        );
    }
}
