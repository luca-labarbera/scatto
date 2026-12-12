use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;

use scatto_hir::{HirTypeDecl, NominalTypeId, Type, TypeDeclKind, TypeKind, TypeTable};

use crate::Program;

const MAX_LAYOUT_SIZE: usize = 1_048_576;
const MAX_LAYOUT_DEPTH: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Layout {
    size: usize,
    align: usize,
}

impl Layout {
    pub const fn new(size: usize, align: usize) -> Self {
        Self { size, align }
    }

    pub const fn size(self) -> usize {
        self.size
    }

    pub const fn align(self) -> usize {
        self.align
    }

    pub fn padding(self) -> usize {
        self.size.saturating_sub(self.align)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayoutError {
    MissingNominalType(NominalTypeId),
    MissingNominalDeclaration(NominalTypeId),
    InvalidDistinctType(NominalTypeId),
    RecursiveNominal(NominalTypeId),
    GenericArity { expected: usize, actual: usize },
    UnresolvedParameter(scatto_hir::TypeParamId),
    InvalidErrorType,
    SizeOverflow,
    LayoutTooLarge(Type),
    DepthLimit(Type),
}

impl fmt::Display for LayoutError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingNominalType(id) => {
                write!(
                    formatter,
                    "nominal type {} is not registered in the type table",
                    id.index()
                )
            }
            Self::MissingNominalDeclaration(id) => write!(
                formatter,
                "nominal type {} has no source declaration",
                id.index()
            ),
            Self::InvalidDistinctType(id) => write!(
                formatter,
                "distinct type {} has no supported scalar underlying type",
                id.index()
            ),
            Self::RecursiveNominal(id) => write!(
                formatter,
                "nominal type {} has a recursive value layout",
                id.index()
            ),
            Self::GenericArity { expected, actual } => write!(
                formatter,
                "generic nominal layout expects {expected} type argument(s), found {actual}"
            ),
            Self::UnresolvedParameter(id) => write!(
                formatter,
                "type parameter {} survived into MIR layout",
                id.index()
            ),
            Self::InvalidErrorType => formatter.write_str("error type has no native layout"),
            Self::SizeOverflow => formatter.write_str("type layout size overflowed"),
            Self::LayoutTooLarge(ty) => {
                write!(formatter, "type {ty:?} exceeds the 1 MiB layout limit")
            }
            Self::DepthLimit(ty) => {
                write!(
                    formatter,
                    "type {ty:?} exceeds the 128-level layout depth limit"
                )
            }
        }
    }
}

impl Error for LayoutError {}

fn contains_type_parameter(types: &TypeTable, ty: Type) -> bool {
    match types.kind(ty) {
        TypeKind::Parameter(_) => true,
        TypeKind::Tuple(elements) => elements
            .iter()
            .any(|element| contains_type_parameter(types, *element)),
        TypeKind::Option(payload) | TypeKind::Array(payload) | TypeKind::Task(payload) => {
            contains_type_parameter(types, *payload)
        }
        TypeKind::Result(ok, error) => {
            contains_type_parameter(types, *ok) || contains_type_parameter(types, *error)
        }
        TypeKind::Map(key, value) => {
            contains_type_parameter(types, *key) || contains_type_parameter(types, *value)
        }
        TypeKind::Nominal { arguments, .. } => arguments
            .iter()
            .any(|argument| contains_type_parameter(types, *argument)),
        _ => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layouts {
    types: TypeTable,
    declarations: BTreeMap<NominalTypeId, HirTypeDecl>,
    layouts: BTreeMap<Type, Layout>,
    fields: BTreeMap<Type, Vec<Type>>,
    variants: BTreeMap<Type, Vec<Vec<Type>>>,
}

impl Layouts {
    pub fn new(program: &Program) -> Result<Self, LayoutError> {
        Self::with_extra_roots(program, std::iter::empty())
    }

    pub fn with_extra_roots(
        program: &Program,
        extra_roots: impl IntoIterator<Item = Type>,
    ) -> Result<Self, LayoutError> {
        let declarations = program
            .type_declarations
            .iter()
            .map(|declaration| (declaration.id, declaration.clone()))
            .collect::<BTreeMap<_, _>>();
        let mut layouts = Self {
            types: program.types.clone(),
            declarations,
            layouts: BTreeMap::new(),
            fields: BTreeMap::new(),
            variants: BTreeMap::new(),
        };
        let mut roots = BTreeSet::new();
        roots.extend([
            Type::String,
            Type::Bytes,
            Type::TextError,
            Type::StringTextResult,
            Type::CharsetError,
            Type::StringCharsetResult,
            Type::RegexPattern,
            Type::RegexError,
            Type::RegexPatternResult,
            Type::TomlDocument,
            Type::TomlError,
            Type::TomlDocumentResult,
            Type::TomlStringResult,
            Type::TomlIntResult,
            Type::TomlBoolResult,
            Type::TomlSchemaError,
            Type::TomlSchemaResult,
            Type::RegexBoolResult,
            Type::RegexFindResult,
            Type::RegexStringResult,
            Type::IndexError,
            Type::CollectionError,
            Type::ServerOptions,
            Type::ServerRoute,
            Type::ServerHeader,
            Type::ServerResponse,
            Type::ServerRequest,
            Type::ServerMethod,
            Type::ServerError,
            Type::ServerAction,
            Type::Server,
            Type::SqlValue,
            Type::SqlKind,
        ]);
        for declaration in layouts.declarations.values() {
            if !declaration.type_parameters.is_empty() {
                continue;
            }
            let ty = layouts
                .types
                .nominal_type(declaration.id)
                .ok_or(LayoutError::MissingNominalType(declaration.id))?;
            roots.insert(ty);
        }
        for function in &program.functions {
            roots.insert(function.signature.return_type);
            roots.extend(function.signature.parameters.iter().copied());
            roots.extend(function.locals.iter().map(|local| local.ty));
            if let Some(frame) = &function.async_frame {
                roots.insert(frame.payload);
            }
            for block in &function.blocks {
                for instruction in &block.instructions {
                    match instruction {
                        crate::Inst::EnvArgs { .. }
                        | crate::Inst::HttpResponseHeaderValues { .. } => {
                            roots.insert(Type::StringArray);
                        }
                        crate::Inst::ArrayEmpty { element, .. } => {
                            roots.insert(*element);
                        }
                        crate::Inst::MapEmpty { key, value, .. } => {
                            roots.insert(*key);
                            roots.insert(*value);
                        }
                        crate::Inst::MapValues { array_type, .. }
                        | crate::Inst::MapEntries { array_type, .. } => {
                            roots.insert(*array_type);
                        }
                        crate::Inst::TaskCreate { payload, .. }
                        | crate::Inst::HttpBody { payload, .. }
                        | crate::Inst::HttpServerStartTask { payload, .. }
                        | crate::Inst::HttpServerStopTask { payload, .. } => {
                            roots.insert(*payload);
                        }
                        crate::Inst::HttpRequest {
                            payload, stream, ..
                        } => {
                            roots.insert(*payload);
                            if *stream {
                                roots.insert(crate::Type::ResponseStream);
                            }
                        }
                        crate::Inst::ProcessCall { .. } => {
                            roots.insert(Type::ProcessTaskPayload);
                        }
                        crate::Inst::HttpStreamNext { payload, .. } => {
                            roots.insert(*payload);
                            roots.insert(crate::Type::ResponseStream);
                        }
                        crate::Inst::HttpStreamHeaderValues { .. } => {
                            roots.extend([Type::ResponseStream, Type::StringArray]);
                        }
                        crate::Inst::HttpStreamStatus { .. }
                        | crate::Inst::HttpStreamClose { .. } => {
                            roots.insert(crate::Type::ResponseStream);
                        }
                        crate::Inst::HttpServerRunTask {
                            payload,
                            next_payload,
                            reply_payload,
                            ..
                        } => {
                            roots.insert(*payload);
                            roots.insert(*next_payload);
                            roots.insert(*reply_payload);
                        }
                        crate::Inst::JsonObjectKeys { .. } => {
                            roots.insert(Type::StringArrayJsonResult);
                        }
                        crate::Inst::JsonDecode {
                            target,
                            result_type,
                            ..
                        } => {
                            roots.insert(*target);
                            roots.insert(*result_type);
                        }
                        crate::Inst::JsonEncode { target, .. } => {
                            roots.insert(*target);
                            roots.insert(Type::StringJsonResult);
                        }
                        crate::Inst::HttpDefaults { .. } => {
                            roots.insert(crate::Type::RequestOptions);
                        }
                        crate::Inst::HttpOptions { .. } | crate::Inst::HttpWithHeader { .. } => {
                            roots.insert(crate::Type::RequestOptions);
                        }
                        crate::Inst::HttpSessionOptions { .. }
                        | crate::Inst::HttpWithRedirectOrigin { .. } => {
                            roots.insert(crate::Type::SessionOptionsResult);
                        }
                        crate::Inst::HttpSessionCreate { .. } => {
                            roots.insert(crate::Type::HttpSession);
                            roots.insert(crate::Type::HttpSessionResult);
                        }
                        crate::Inst::HttpHeader { .. } => {
                            roots.insert(crate::Type::Header);
                        }
                        _ => {}
                    }
                    if matches!(instruction, crate::Inst::HttpServerRunTask { .. }) {
                        roots.extend([
                            crate::Type::ServerRequestResult,
                            crate::Type::ServerUnitResult,
                            crate::Type::ServerActionResult,
                            crate::Type::ServerResponseResult,
                        ]);
                    }
                }
            }
        }
        roots.extend(extra_roots);
        // Container values are opaque pointers at the native value-layout
        // layer, but descriptor generation also needs their nested child
        // layouts. Walk concrete aggregate/container shapes so a scalar child
        // such as Int does not need to appear in an unrelated local, parameter
        // or result type.
        let mut pending = roots.iter().copied().collect::<Vec<_>>();
        let mut expanded = BTreeSet::new();
        while let Some(ty) = pending.pop() {
            if !expanded.insert(ty) || contains_type_parameter(&layouts.types, ty) {
                continue;
            }
            layouts.compute(ty, 0, &mut BTreeSet::new())?;
            let mut children = match layouts.types.kind(ty) {
                TypeKind::Tuple(elements) => elements.clone(),
                TypeKind::Option(payload) | TypeKind::Array(payload) | TypeKind::Task(payload) => {
                    vec![*payload]
                }
                TypeKind::Result(ok, error) => vec![*ok, *error],
                TypeKind::Map(key, value) => vec![*key, *value],
                _ => Vec::new(),
            };
            if let Some(fields) = layouts.fields(ty) {
                children.extend(fields);
            }
            if let Some(variants) = layouts.variants(ty) {
                children.extend(variants.into_iter().flatten());
            }
            for child in children {
                if contains_type_parameter(&layouts.types, child) {
                    continue;
                }
                if roots.insert(child) {
                    pending.push(child);
                }
            }
        }
        for ty in roots {
            layouts.compute(ty, 0, &mut BTreeSet::new())?;
        }
        Ok(layouts)
    }

    pub const fn max_size() -> usize {
        MAX_LAYOUT_SIZE
    }

    pub const fn max_depth() -> usize {
        MAX_LAYOUT_DEPTH
    }

    pub fn layout(&self, ty: Type) -> Option<Layout> {
        self.layouts.get(&ty).copied()
    }

    pub fn kind(&self, ty: Type) -> &TypeKind {
        self.types.kind(ty)
    }

    pub fn name(&self, ty: Type) -> String {
        self.types.name(ty)
    }

    pub fn fields(&self, ty: Type) -> Option<Vec<Type>> {
        match self.types.kind(ty) {
            TypeKind::Tuple(elements) => Some(elements.clone()),
            TypeKind::Nominal {
                declaration,
                arguments,
            } => {
                if let Some(fields) = self.fields.get(&ty) {
                    return Some(fields.clone());
                }
                if !arguments.is_empty() {
                    return None;
                }
                let declaration = self.declarations.get(declaration)?;
                (declaration.kind == TypeDeclKind::Struct)
                    .then(|| declaration.fields.iter().map(|field| field.ty).collect())
            }
            _ => None,
        }
    }

    pub fn variants(&self, ty: Type) -> Option<Vec<Vec<Type>>> {
        match self.types.kind(ty) {
            TypeKind::Option(payload) => Some(vec![Vec::new(), vec![*payload]]),
            TypeKind::Result(ok, error) => Some(vec![vec![*error], vec![*ok]]),
            TypeKind::NumericError => Some(vec![Vec::new(); 4]),
            TypeKind::TextError | TypeKind::CharsetError => Some(vec![Vec::new(); 3]),
            TypeKind::IndexError | TypeKind::CollectionError => Some(vec![Vec::new(); 1]),
            TypeKind::FsError => Some(vec![Vec::new(); 5]),
            TypeKind::EnvError => Some(vec![Vec::new(); 1]),
            TypeKind::RandomError => Some(vec![Vec::new(); 2]),
            TypeKind::JsonError => Some(vec![vec![Type::String]; 6]),
            TypeKind::TomlError => Some(vec![
                vec![Type::Int],
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
            ]),
            TypeKind::TomlSchemaError => Some(vec![
                vec![Type::Int],
                vec![Type::String],
                vec![Type::String],
                vec![Type::String],
                vec![Type::String],
                Vec::new(),
            ]),
            TypeKind::RegexError => Some(vec![Vec::new(); 6]),
            TypeKind::CompressError => Some(vec![Vec::new(); 2]),
            TypeKind::ProcessError => {
                Some(vec![Vec::new(); scatto_hir::ProcessErrorVariant::ALL.len()])
            }
            TypeKind::HtmlError => Some(vec![
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                vec![Type::Int],
                Vec::new(),
                Vec::new(),
                Vec::new(),
            ]),
            TypeKind::PathError => Some(vec![Vec::new(); 2]),
            TypeKind::TaskError => Some(vec![Vec::new(); 4]),
            TypeKind::Nominal {
                declaration,
                arguments,
            } => {
                if let Some(variants) = self.variants.get(&ty) {
                    return Some(variants.clone());
                }
                if !arguments.is_empty() {
                    return None;
                }
                let declaration = self.declarations.get(declaration)?;
                (declaration.kind == TypeDeclKind::Enum).then(|| {
                    declaration
                        .variants
                        .iter()
                        .map(|variant| variant.payload.clone())
                        .collect()
                })
            }
            _ => None,
        }
    }

    pub fn field_offset(&self, ty: Type, index: usize) -> Option<usize> {
        let fields = self.fields(ty)?;
        if index >= fields.len() {
            return None;
        }
        let mut offset = 0usize;
        for field in fields.iter().take(index) {
            let layout = self.layout(*field)?;
            offset = align_up(offset, layout.align()).ok()?;
            offset = offset.checked_add(layout.size())?;
        }
        let layout = self.layout(*fields.get(index)?)?;
        align_up(offset, layout.align()).ok()
    }

    pub fn payload_offset(&self, ty: Type) -> Option<usize> {
        self.variants(ty)?;
        align_up(4, self.layout(ty)?.align()).ok()
    }

    pub fn variant_field_offset(&self, ty: Type, tag: u32, index: usize) -> Option<usize> {
        let variants = self.variants(ty)?;
        let payload = variants.get(tag as usize)?;
        if index >= payload.len() {
            return None;
        }
        let mut offset = self.payload_offset(ty)?;
        for field in payload.iter().take(index) {
            let layout = self.layout(*field)?;
            offset = align_up(offset, layout.align()).ok()?;
            offset = offset.checked_add(layout.size())?;
        }
        let layout = self.layout(payload[index])?;
        align_up(offset, layout.align()).ok()
    }

    fn compute(
        &mut self,
        ty: Type,
        depth: usize,
        visiting: &mut BTreeSet<Type>,
    ) -> Result<Layout, LayoutError> {
        if let Some(layout) = self.layouts.get(&ty) {
            return Ok(*layout);
        }
        if depth >= MAX_LAYOUT_DEPTH {
            return Err(LayoutError::DepthLimit(ty));
        }
        let kind = self.types.kind(ty).clone();
        let layout = match kind {
            TypeKind::Error => return Err(LayoutError::InvalidErrorType),
            TypeKind::Parameter(id) => {
                return Err(LayoutError::UnresolvedParameter(id));
            }
            TypeKind::Unit => Layout::new(0, 1),
            TypeKind::Bool => Layout::new(1, 1),
            TypeKind::Integer { bits, .. } | TypeKind::Float { bits } => {
                let size = usize::from(bits) / 8;
                Layout::new(size, size)
            }
            TypeKind::String
            | TypeKind::Bytes
            | TypeKind::HtmlDocument
            | TypeKind::RegexPattern
            | TypeKind::HtmlNode
            | TypeKind::Array(_)
            | TypeKind::Map(_, _) => Layout::new(8, 8),
            TypeKind::Task(_) => Layout::new(8, 8),
            TypeKind::JsonValue => Layout::new(16, 8),
            TypeKind::NumericError => tagged_layout(Layout::new(0, 1))?,
            TypeKind::TextError | TypeKind::CharsetError => tagged_layout(Layout::new(0, 1))?,
            TypeKind::IndexError | TypeKind::CollectionError => tagged_layout(Layout::new(0, 1))?,
            TypeKind::FsError => tagged_layout(Layout::new(0, 1))?,
            TypeKind::EnvError => tagged_layout(Layout::new(0, 1))?,
            TypeKind::RandomError => tagged_layout(Layout::new(0, 1))?,
            TypeKind::JsonError => tagged_layout(Layout::new(8, 8))?,
            TypeKind::TomlError => tagged_layout(Layout::new(8, 8))?,
            TypeKind::TomlSchemaError => tagged_layout(Layout::new(8, 8))?,
            TypeKind::RegexError => tagged_layout(Layout::new(0, 1))?,
            TypeKind::CompressError | TypeKind::ProcessError => tagged_layout(Layout::new(0, 1))?,
            TypeKind::HtmlError => tagged_layout(Layout::new(8, 8))?,
            TypeKind::PathError => tagged_layout(Layout::new(0, 1))?,
            TypeKind::TaskError => tagged_layout(Layout::new(0, 1))?,
            TypeKind::Opaque(_) => Layout::new(8, 8),
            TypeKind::Resource(_) => Layout::new(8, 8),
            TypeKind::Tuple(elements) => {
                let fields = elements
                    .iter()
                    .map(|element| self.compute(*element, depth + 1, visiting))
                    .collect::<Result<Vec<_>, _>>()?;
                fields_layout(&fields)?
            }
            TypeKind::Option(payload) => {
                let payload = self.compute(payload, depth + 1, visiting)?;
                tagged_layout(payload)?
            }
            TypeKind::Result(ok, error) => {
                let ok = self.compute(ok, depth + 1, visiting)?;
                let error = self.compute(error, depth + 1, visiting)?;
                tagged_layout(Layout::new(
                    ok.size().max(error.size()),
                    ok.align().max(error.align()),
                ))?
            }
            TypeKind::Nominal {
                declaration,
                arguments,
            } => {
                if !visiting.insert(ty) {
                    return Err(LayoutError::RecursiveNominal(declaration));
                }
                let source = self
                    .declarations
                    .get(&declaration)
                    .cloned()
                    .ok_or(LayoutError::MissingNominalDeclaration(declaration))?;
                if source.type_parameters.len() != arguments.len() {
                    return Err(LayoutError::GenericArity {
                        expected: source.type_parameters.len(),
                        actual: arguments.len(),
                    });
                }
                let mut substitutions = BTreeMap::new();
                for (parameter, argument) in source.type_parameters.iter().zip(&arguments) {
                    let parameter_type = parameter.ty.ok_or(LayoutError::GenericArity {
                        expected: source.type_parameters.len(),
                        actual: arguments.len(),
                    })?;
                    let TypeKind::Parameter(parameter_id) = self.types.kind(parameter_type) else {
                        return Err(LayoutError::GenericArity {
                            expected: source.type_parameters.len(),
                            actual: arguments.len(),
                        });
                    };
                    substitutions.insert(*parameter_id, *argument);
                }
                match source.kind {
                    TypeDeclKind::Struct => {
                        let field_types = source
                            .fields
                            .iter()
                            .map(|field| self.types.substitute(field.ty, &substitutions))
                            .collect::<Vec<_>>();
                        let fields = field_types
                            .iter()
                            .map(|field| self.compute(*field, depth + 1, visiting))
                            .collect::<Result<Vec<_>, _>>()?;
                        self.fields.insert(ty, field_types);
                        fields_layout(&fields)?
                    }
                    TypeDeclKind::Enum => {
                        let variant_types = source
                            .variants
                            .iter()
                            .map(|variant| {
                                variant
                                    .payload
                                    .iter()
                                    .map(|payload| self.types.substitute(*payload, &substitutions))
                                    .collect::<Vec<_>>()
                            })
                            .collect::<Vec<_>>();
                        let mut payload_size = 0usize;
                        let mut payload_align = 1usize;
                        for variant in &variant_types {
                            let fields = variant
                                .iter()
                                .map(|payload| self.compute(*payload, depth + 1, visiting))
                                .collect::<Result<Vec<_>, _>>()?;
                            let payload = fields_layout(&fields)?;
                            payload_size = payload_size.max(payload.size());
                            payload_align = payload_align.max(payload.align());
                        }
                        self.variants.insert(ty, variant_types);
                        tagged_layout(Layout::new(payload_size, payload_align))?
                    }
                    TypeDeclKind::Distinct => {
                        let underlying = source
                            .underlying_type
                            .filter(|underlying| underlying.is_distinct_underlying())
                            .ok_or(LayoutError::InvalidDistinctType(declaration))?;
                        self.compute(underlying, depth + 1, visiting)?
                    }
                    TypeDeclKind::Alias => {
                        let underlying = source
                            .underlying_type
                            .ok_or(LayoutError::InvalidDistinctType(declaration))?;
                        self.compute(underlying, depth + 1, visiting)?
                    }
                }
            }
        };
        visiting.remove(&ty);
        if layout.size() > MAX_LAYOUT_SIZE {
            return Err(LayoutError::LayoutTooLarge(ty));
        }
        self.layouts.insert(ty, layout);
        Ok(layout)
    }
}

fn fields_layout(fields: &[Layout]) -> Result<Layout, LayoutError> {
    let mut offset = 0usize;
    let mut align = 1usize;
    for field in fields {
        align = align.max(field.align());
        offset = align_up(offset, field.align())?
            .checked_add(field.size())
            .ok_or(LayoutError::SizeOverflow)?;
    }
    let size = align_up(offset, align)?;
    Ok(Layout::new(size, align))
}

fn tagged_layout(payload: Layout) -> Result<Layout, LayoutError> {
    let align = payload.align().max(4);
    let payload_offset = align_up(4, align)?;
    let size = align_up(
        payload_offset
            .checked_add(payload.size())
            .ok_or(LayoutError::SizeOverflow)?,
        align,
    )?;
    Ok(Layout::new(size, align))
}

fn align_up(value: usize, align: usize) -> Result<usize, LayoutError> {
    if align == 0 || !align.is_power_of_two() {
        return Err(LayoutError::SizeOverflow);
    }
    value
        .checked_add(align - 1)
        .map(|value| value & !(align - 1))
        .ok_or(LayoutError::SizeOverflow)
}
