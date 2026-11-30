//! Canonical public-interface and module-code hashes.

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;

use scatto_hir::{
    Analysis, Effect, HirFunction, HirModule, HirTypeDecl, ModuleSource, Type, TypeDeclKind,
    Visibility,
};
use scatto_source::SourceHash;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleInterface {
    pub source_path: String,
    pub module_path: String,
    pub source_hash: String,
    pub public_surface_hash: String,
    pub layout_hash: String,
    pub private_code_hash: String,
    pub generic_bodies_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageInterface {
    pub modules: Vec<ModuleInterface>,
    pub public_surface_hash: String,
    pub private_code_hash: String,
    pub generic_bodies_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceError {
    message: String,
}

impl InterfaceError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for InterfaceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl Error for InterfaceError {}

pub fn compute(
    analysis: &Analysis,
    sources: &[ModuleSource],
) -> Result<PackageInterface, InterfaceError> {
    if analysis.has_errors() {
        return Err(InterfaceError::new(
            "cannot compute interfaces from erroneous analysis",
        ));
    }
    let source_text = sources
        .iter()
        .map(|source| (source.path(), source.text()))
        .collect::<BTreeMap<_, _>>();
    let mut modules = Vec::with_capacity(analysis.modules.len());
    for module in &analysis.modules {
        let text = source_text
            .get(module.source_path.as_str())
            .ok_or_else(|| {
                InterfaceError::new(format!(
                    "source text for `{}` is missing from interface input",
                    module.source_path
                ))
            })?;
        modules.push(module_interface(analysis, module, text)?);
    }
    modules.sort_by(|left, right| left.source_path.cmp(&right.source_path));

    let mut public = CanonicalHasher::new();
    for module in &modules {
        public.field("module");
        public.field(&module.source_path);
        public.field(&module.public_surface_hash);
        public.field(&module.layout_hash);
    }
    let mut code = CanonicalHasher::new();
    for module in &modules {
        code.field("module");
        code.field(&module.source_path);
        code.field(&module.private_code_hash);
    }
    let mut generic = CanonicalHasher::new();
    for module in &modules {
        generic.field("module");
        generic.field(&module.source_path);
        generic.field(&module.generic_bodies_hash);
    }
    Ok(PackageInterface {
        modules,
        public_surface_hash: public.finish(),
        private_code_hash: code.finish(),
        generic_bodies_hash: generic.finish(),
    })
}

fn module_interface(
    analysis: &Analysis,
    module: &HirModule,
    source: &str,
) -> Result<ModuleInterface, InterfaceError> {
    let mut public = CanonicalHasher::new();
    let mut declarations = module.types.iter().collect::<Vec<_>>();
    declarations.sort_by(|left, right| left.name.cmp(&right.name));
    for declaration in &declarations {
        if declaration.visibility == Visibility::Public {
            hash_type_declaration(analysis, &mut public, declaration)?;
        }
    }
    let mut functions = module.functions.iter().collect::<Vec<_>>();
    functions.sort_by(|left, right| left.name.cmp(&right.name));
    for function in &functions {
        if function.visibility == Visibility::Public {
            hash_function_signature(analysis, &mut public, function)?;
        }
    }

    let mut layout = CanonicalHasher::new();
    for declaration in &declarations {
        hash_type_layout(analysis, &mut layout, declaration)?;
    }

    let mut private_code = CanonicalHasher::new();
    for function in &functions {
        hash_function_body(&mut private_code, function, module, source)?;
    }
    let mut generic_code = CanonicalHasher::new();
    for function in &functions {
        if !function.signature.type_parameters.is_empty() {
            hash_function_body(&mut generic_code, function, module, source)?;
        }
    }

    Ok(ModuleInterface {
        source_path: module.source_path.clone(),
        module_path: module.path.to_string(),
        source_hash: SourceHash::of(source.as_bytes()).to_hex(),
        public_surface_hash: public.finish(),
        layout_hash: layout.finish(),
        private_code_hash: private_code.finish(),
        generic_bodies_hash: generic_code.finish(),
    })
}

fn hash_type_declaration(
    analysis: &Analysis,
    hasher: &mut CanonicalHasher,
    declaration: &HirTypeDecl,
) -> Result<(), InterfaceError> {
    hasher.field("type");
    hasher.field(&declaration.name);
    hasher.field(type_kind(declaration.kind));
    hasher.field(visibility(declaration.visibility));
    for parameter in &declaration.type_parameters {
        hasher.field("type-parameter");
        hasher.field(&parameter.name);
    }
    for field in &declaration.fields {
        hasher.field("field");
        hasher.field(&field.name);
        hasher.field(visibility(field.visibility));
        hasher.field(&type_name(analysis, field.ty)?);
    }
    for variant in &declaration.variants {
        hasher.field("variant");
        hasher.field(&variant.name);
        for payload in &variant.payload {
            hasher.field(&type_name(analysis, *payload)?);
        }
    }
    if let Some(underlying) = declaration.underlying_type {
        hasher.field("underlying-type");
        hasher.field(&type_name(analysis, underlying)?);
    }
    Ok(())
}

fn hash_type_layout(
    analysis: &Analysis,
    hasher: &mut CanonicalHasher,
    declaration: &HirTypeDecl,
) -> Result<(), InterfaceError> {
    hasher.field("layout");
    hasher.field(&declaration.name);
    hasher.field(type_kind(declaration.kind));
    for parameter in &declaration.type_parameters {
        hasher.field(&parameter.name);
    }
    for field in &declaration.fields {
        hasher.field(&field.name);
        hasher.field(&type_name(analysis, field.ty)?);
    }
    for variant in &declaration.variants {
        hasher.field(&variant.name);
        for payload in &variant.payload {
            hasher.field(&type_name(analysis, *payload)?);
        }
    }
    if let Some(underlying) = declaration.underlying_type {
        hasher.field("underlying-type");
        hasher.field(&type_name(analysis, underlying)?);
    }
    Ok(())
}

fn hash_function_signature(
    analysis: &Analysis,
    hasher: &mut CanonicalHasher,
    function: &HirFunction,
) -> Result<(), InterfaceError> {
    hasher.field("function");
    hasher.field(&function.name);
    hasher.field(visibility(function.visibility));
    for parameter in &function.signature.type_parameters {
        hasher.field("type-parameter");
        hasher.field(&parameter.name);
    }
    for parameter in &function.signature.parameters {
        let ty = parameter.ty.ok_or_else(|| unresolved_signature(function))?;
        hasher.field(&type_name(analysis, ty)?);
    }
    let return_type = function
        .signature
        .return_type
        .ok_or_else(|| unresolved_signature(function))?;
    hasher.field(&type_name(analysis, return_type)?);
    for effect in &function.signature.effects {
        hasher.field(effect_name(*effect));
    }
    Ok(())
}

fn hash_function_body(
    hasher: &mut CanonicalHasher,
    function: &HirFunction,
    module: &HirModule,
    source: &str,
) -> Result<(), InterfaceError> {
    let start = function.body.span.start_byte();
    let end = function.body.span.end_byte();
    let body = source.get(start..end).ok_or_else(|| {
        InterfaceError::new(format!(
            "body span {}..{} for `{}` is outside `{}`",
            start, end, function.name, module.source_path
        ))
    })?;
    hasher.field("function-body");
    hasher.field(&function.name);
    if function.signature.type_parameters.is_empty() {
        hasher.field("concrete");
    } else {
        hasher.field("generic");
    }
    hasher.field(body);
    Ok(())
}

fn unresolved_signature(function: &HirFunction) -> InterfaceError {
    InterfaceError::new(format!(
        "function `{}` has an unresolved public signature",
        function.name
    ))
}

fn type_name(analysis: &Analysis, ty: Type) -> Result<String, InterfaceError> {
    if ty == Type::Error {
        return Err(InterfaceError::new(
            "error type cannot appear in a canonical interface",
        ));
    }
    Ok(analysis.types.name(ty))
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

fn effect_name(effect: Effect) -> &'static str {
    effect.name()
}

struct CanonicalHasher(blake3::Hasher);

impl CanonicalHasher {
    fn new() -> Self {
        Self(blake3::Hasher::new())
    }

    fn field(&mut self, value: &str) {
        self.0.update(&(value.len() as u64).to_le_bytes());
        self.0.update(value.as_bytes());
    }

    fn finish(self) -> String {
        self.0.finalize().to_hex().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scatto_hir::analyze;

    fn interface(sources: &[(&str, &str)]) -> PackageInterface {
        let modules = sources
            .iter()
            .map(|(path, text)| ModuleSource::new(*path, *text))
            .collect::<Vec<_>>();
        let analysis = analyze(modules.clone());
        assert!(
            analysis.diagnostics.is_empty(),
            "{:?}",
            analysis.diagnostics
        );
        compute(&analysis, &modules).expect("interface")
    }

    #[test]
    fn body_edit_keeps_the_public_surface_hash() {
        let before = interface(&[(
            "src/main.sctt",
            "pub fn answer() -> Int {\n    return 42\n}\nfn main() -> Unit {\n    let value = answer()\n}\n",
        )]);
        let after = interface(&[(
            "src/main.sctt",
            "pub fn answer() -> Int {\n    return 43\n}\nfn main() -> Unit {\n    let value = answer()\n}\n",
        )]);
        assert_eq!(
            before.modules[0].public_surface_hash,
            after.modules[0].public_surface_hash
        );
        assert_ne!(
            before.modules[0].private_code_hash,
            after.modules[0].private_code_hash
        );
    }

    #[test]
    fn signature_edit_changes_the_public_surface_hash() {
        let before = interface(&[(
            "src/main.sctt",
            "pub fn answer() -> Int {\n    return 42\n}\nfn main() -> Unit {\n}\n",
        )]);
        let after = interface(&[(
            "src/main.sctt",
            "pub fn answer() -> U8 {\n    return 42\n}\nfn main() -> Unit {\n}\n",
        )]);
        assert_ne!(
            before.modules[0].public_surface_hash,
            after.modules[0].public_surface_hash
        );
    }

    #[test]
    fn layout_and_generic_body_changes_are_visible() {
        let before = interface(&[(
            "src/main.sctt",
            "pub struct Box<T> {\n    value: T,\n}\npub fn identity<T>(value: T) -> T {\n    return value\n}\nfn main() -> Unit {\n}\n",
        )]);
        let layout = interface(&[(
            "src/main.sctt",
            "pub struct Box<T> {\n    value: T,\n    extra: T,\n}\npub fn identity<T>(value: T) -> T {\n    return value\n}\nfn main() -> Unit {\n}\n",
        )]);
        assert_ne!(before.modules[0].layout_hash, layout.modules[0].layout_hash);
        assert_ne!(
            before.modules[0].public_surface_hash,
            layout.modules[0].public_surface_hash
        );

        let generic = interface(&[(
            "src/main.sctt",
            "pub struct Box<T> {\n    value: T,\n}\npub fn identity<T>(value: T) -> T {\n    let copy = value\n    return copy\n}\nfn main() -> Unit {\n}\n",
        )]);
        assert_eq!(
            before.modules[0].public_surface_hash,
            generic.modules[0].public_surface_hash
        );
        assert_ne!(
            before.modules[0].generic_bodies_hash,
            generic.modules[0].generic_bodies_hash
        );
    }
}
