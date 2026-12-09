use std::collections::{BTreeMap, BTreeSet};

use scatto_diagnostics::{Diagnostic, DiagnosticCode};
use scatto_hir::{HirTypeDecl, NominalTypeId, Span, Type, TypeDeclKind, TypeKind, TypeTable};

use crate::checker::DiagnosticSink;

const MAX_LAYOUT_SIZE: usize = 1_048_576;
const MAX_LAYOUT_DEPTH: usize = 128;

#[derive(Default)]
struct LayoutState {
    states: BTreeMap<Type, u8>,
    layouts: BTreeMap<Type, (usize, usize)>,
    cycles_reported: BTreeSet<Type>,
    depth_reported: bool,
    sizes_reported: BTreeSet<Type>,
}

pub(crate) fn validate_aggregate_layouts(
    types: &mut TypeTable,
    declarations: &BTreeMap<NominalTypeId, HirTypeDecl>,
    roots: &[(Type, Span)],
    diagnostics: &mut DiagnosticSink,
) {
    let mut state = LayoutState::default();
    let mut validated = BTreeSet::new();
    for (ty, span) in roots {
        if !validated.insert(*ty) {
            continue;
        }
        let _ = type_layout(*ty, types, declarations, &mut state, diagnostics, span, 0);
    }
}

fn nominal_layout(
    ty: Type,
    types: &mut TypeTable,
    declarations: &BTreeMap<NominalTypeId, HirTypeDecl>,
    state: &mut LayoutState,
    diagnostics: &mut DiagnosticSink,
    root_span: &Span,
    depth: usize,
) -> Option<(usize, usize)> {
    if let Some(layout) = state.layouts.get(&ty) {
        return Some(*layout);
    }
    match state.states.get(&ty).copied() {
        Some(1) => {
            if state.cycles_reported.insert(ty)
                && let TypeKind::Nominal { declaration, .. } = types.kind(ty)
                && let Some(declaration) = declarations.get(declaration)
            {
                diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E2007,
                    "recursive aggregate type has infinite layout",
                    Some(declaration.name_span.clone()),
                ));
            }
            return None;
        }
        Some(2) => return None,
        _ => {}
    }
    let TypeKind::Nominal {
        declaration,
        arguments,
    } = types.kind(ty).clone()
    else {
        return None;
    };
    let source = declarations.get(&declaration)?.clone();
    let mut substitutions = BTreeMap::new();
    for (parameter, argument) in source.type_parameters.iter().zip(arguments) {
        let parameter_type = parameter.ty?;
        let TypeKind::Parameter(parameter_id) = types.kind(parameter_type) else {
            return None;
        };
        substitutions.insert(*parameter_id, argument);
    }
    if substitutions.len() != source.type_parameters.len() {
        return None;
    }
    state.states.insert(ty, 1);
    let layout = (|| match source.kind {
        TypeDeclKind::Struct => {
            let fields = source
                .fields
                .iter()
                .map(|field| types.substitute(field.ty, &substitutions))
                .collect::<Vec<_>>();
            let mut layouts = Vec::with_capacity(fields.len());
            for field in fields {
                layouts.push(type_layout(
                    field,
                    types,
                    declarations,
                    state,
                    diagnostics,
                    root_span,
                    depth + 1,
                )?);
            }
            sequence_layout(layouts)
        }
        TypeDeclKind::Enum => {
            let variants = source
                .variants
                .iter()
                .map(|variant| {
                    variant
                        .payload
                        .iter()
                        .map(|payload| types.substitute(*payload, &substitutions))
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>();
            let mut payload_size = 0usize;
            let mut payload_align = 1usize;
            for payload in variants {
                let mut fields = Vec::with_capacity(payload.len());
                for field in payload {
                    fields.push(type_layout(
                        field,
                        types,
                        declarations,
                        state,
                        diagnostics,
                        root_span,
                        depth + 1,
                    )?);
                }
                let variant_layout = sequence_layout(fields)?;
                payload_size = payload_size.max(variant_layout.0);
                payload_align = payload_align.max(variant_layout.1);
            }
            tagged_layout(payload_size, payload_align)
        }
        TypeDeclKind::Distinct => {
            let underlying = source.underlying_type?;
            type_layout(
                underlying,
                types,
                declarations,
                state,
                diagnostics,
                root_span,
                depth + 1,
            )
        }
        TypeDeclKind::Alias => {
            let underlying = source.underlying_type?;
            type_layout(
                underlying,
                types,
                declarations,
                state,
                diagnostics,
                root_span,
                depth + 1,
            )
        }
    })();
    if let Some(layout) = layout {
        state.states.insert(ty, 2);
        state.layouts.insert(ty, layout);
    } else {
        state.states.insert(ty, 0);
    }
    layout
}

fn type_layout(
    ty: Type,
    types: &mut TypeTable,
    declarations: &BTreeMap<NominalTypeId, HirTypeDecl>,
    state: &mut LayoutState,
    diagnostics: &mut DiagnosticSink,
    root_span: &Span,
    depth: usize,
) -> Option<(usize, usize)> {
    if depth >= MAX_LAYOUT_DEPTH {
        if !state.depth_reported {
            state.depth_reported = true;
            diagnostics.push(Diagnostic::error(
                DiagnosticCode::E0004,
                "aggregate layout depth exceeds the 128-level limit",
                Some(root_span.clone()),
            ));
        }
        return None;
    }
    let kind = types.kind(ty).clone();
    let layout = match kind {
        TypeKind::Error => return None,
        TypeKind::Unit => (0, 1),
        TypeKind::Bool => (1, 1),
        TypeKind::Parameter(_) => return None,
        TypeKind::Integer { bits, .. } | TypeKind::Float { bits } => {
            let size = (bits as usize) / 8;
            (size, size)
        }
        TypeKind::String | TypeKind::Bytes | TypeKind::Array(_) | TypeKind::Map(_, _) => (8, 8),
        TypeKind::Task(_) => (8, 8),
        TypeKind::JsonValue => (16, 8),
        TypeKind::HtmlDocument | TypeKind::HtmlNode | TypeKind::RegexPattern => (8, 8),
        TypeKind::NumericError => tagged_layout(0, 1)?,
        TypeKind::TextError
        | TypeKind::CharsetError
        | TypeKind::RegexError
        | TypeKind::CompressError
        | TypeKind::ProcessError => tagged_layout(0, 1)?,
        TypeKind::IndexError | TypeKind::CollectionError => tagged_layout(0, 1)?,
        TypeKind::FsError => tagged_layout(0, 1)?,
        TypeKind::EnvError => tagged_layout(0, 1)?,
        TypeKind::RandomError => tagged_layout(0, 1)?,
        TypeKind::JsonError
        | TypeKind::HtmlError
        | TypeKind::TomlError
        | TypeKind::TomlSchemaError => tagged_layout_payload((8, 8))?,
        TypeKind::PathError | TypeKind::TaskError => tagged_layout(0, 1)?,
        TypeKind::Opaque(_) => (8, 8),
        TypeKind::Resource(_) => (8, 8),
        TypeKind::Tuple(elements) => {
            let mut layouts = Vec::with_capacity(elements.len());
            for element in elements {
                layouts.push(type_layout(
                    element,
                    types,
                    declarations,
                    state,
                    diagnostics,
                    root_span,
                    depth + 1,
                )?);
            }
            sequence_layout(layouts)?
        }
        TypeKind::Option(payload) => tagged_layout_payload(type_layout(
            payload,
            types,
            declarations,
            state,
            diagnostics,
            root_span,
            depth + 1,
        )?)?,
        TypeKind::Result(ok, error) => {
            let ok = type_layout(
                ok,
                types,
                declarations,
                state,
                diagnostics,
                root_span,
                depth + 1,
            )?;
            let error = type_layout(
                error,
                types,
                declarations,
                state,
                diagnostics,
                root_span,
                depth + 1,
            )?;
            tagged_layout(ok.0.max(error.0), ok.1.max(error.1))?
        }
        TypeKind::Nominal { .. } => nominal_layout(
            ty,
            types,
            declarations,
            state,
            diagnostics,
            root_span,
            depth + 1,
        )?,
    };
    if layout.0 > MAX_LAYOUT_SIZE {
        if state.sizes_reported.insert(ty) {
            diagnostics.push(Diagnostic::error(
                DiagnosticCode::E0004,
                "aggregate layout exceeds 1 MiB",
                Some(root_span.clone()),
            ));
        }
        return None;
    }
    Some(layout)
}

fn tagged_layout(payload_size: usize, payload_align: usize) -> Option<(usize, usize)> {
    let align = payload_align.max(4);
    let offset = aligned(4, align)?;
    Some((aligned(offset.checked_add(payload_size)?, align)?, align))
}

fn tagged_layout_payload(payload: (usize, usize)) -> Option<(usize, usize)> {
    tagged_layout(payload.0, payload.1)
}

fn sequence_layout(layouts: Vec<(usize, usize)>) -> Option<(usize, usize)> {
    let mut offset = 0usize;
    let mut align = 1usize;
    for (size, field_align) in layouts {
        align = align.max(field_align);
        offset = aligned(offset, field_align)?.checked_add(size)?;
    }
    Some((aligned(offset, align)?, align))
}

fn aligned(value: usize, align: usize) -> Option<usize> {
    if align == 0 {
        return None;
    }
    value
        .checked_add(align - 1)
        .map(|value| value & !(align - 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout_of(types: &mut TypeTable, ty: Type) -> Option<(usize, usize)> {
        let declarations = BTreeMap::new();
        let mut state = LayoutState::default();
        let mut diagnostics = DiagnosticSink::default();
        let span = Span::new("test.sctt", 0, 0).expect("valid test span");
        type_layout(
            ty,
            types,
            &declarations,
            &mut state,
            &mut diagnostics,
            &span,
            0,
        )
    }

    #[test]
    fn std_http_types_have_handle_layouts() {
        let mut types = TypeTable::default();
        assert_eq!(layout_of(&mut types, Type::RequestOptions), Some((8, 8)));
        assert_eq!(layout_of(&mut types, Type::Header), Some((8, 8)));
        assert_eq!(layout_of(&mut types, Type::Response), Some((8, 8)));
        assert_eq!(layout_of(&mut types, Type::HttpError), Some((8, 8)));
        let bytes = layout_of(&mut types, Type::BytesHttpResult).expect("bytes result layout");
        assert_eq!(bytes.1, 8);
        assert!(bytes.0 >= 8);
        let response =
            layout_of(&mut types, Type::ResponseHttpResult).expect("response result layout");
        assert_eq!(response.1, 8);
        assert!(response.0 >= 8);
    }

    #[test]
    fn toml_schema_result_preserves_the_managed_error_payload_layout() {
        let mut types = TypeTable::default();
        assert_eq!(layout_of(&mut types, Type::TomlSchemaError), Some((16, 8)));
        assert_eq!(layout_of(&mut types, Type::TomlSchemaResult), Some((24, 8)));
    }
}
