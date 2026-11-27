use std::collections::{BTreeMap, BTreeSet};

use scatto_diagnostics::{Diagnostic, DiagnosticCode};
use scatto_hir::{HirTypeDecl, NominalTypeId, Span, Type, TypeDeclKind, TypeKind, TypeTable};

use crate::checker::DiagnosticSink;

const MAX_LAYOUT_SIZE: usize = 1_048_576;
const MAX_LAYOUT_DEPTH: usize = 128;

#[derive(Default)]
struct LayoutState {
    states: BTreeMap<NominalTypeId, u8>,
    layouts: BTreeMap<NominalTypeId, (usize, usize)>,
    cycles_reported: BTreeSet<NominalTypeId>,
    depth_reported: bool,
    sizes_reported: BTreeSet<Type>,
}

pub(crate) fn validate_aggregate_layouts(
    types: &TypeTable,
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
    id: NominalTypeId,
    types: &TypeTable,
    declarations: &BTreeMap<NominalTypeId, HirTypeDecl>,
    state: &mut LayoutState,
    diagnostics: &mut DiagnosticSink,
    root_span: &Span,
    depth: usize,
) -> Option<(usize, usize)> {
    if let Some(layout) = state.layouts.get(&id) {
        return Some(*layout);
    }
    match state.states.get(&id).copied() {
        Some(1) => {
            if state.cycles_reported.insert(id)
                && let Some(declaration) = declarations.get(&id)
            {
                diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E2007,
                    "recursive aggregate type has infinite layout",
                    Some(declaration.name_span.clone()),
                ));
            }
            return None;
        }
        Some(2) => {
            return declaration_layout(
                declarations.get(&id)?,
                types,
                declarations,
                state,
                diagnostics,
                root_span,
                depth,
            );
        }
        _ => {}
    }
    state.states.insert(id, 1);
    let layout = declaration_layout(
        declarations.get(&id)?,
        types,
        declarations,
        state,
        diagnostics,
        root_span,
        depth,
    );
    if let Some(layout) = layout {
        state.states.insert(id, 2);
        state.layouts.insert(id, layout);
    } else {
        state.states.insert(id, 0);
    }
    layout
}

fn declaration_layout(
    declaration: &HirTypeDecl,
    types: &TypeTable,
    declarations: &BTreeMap<NominalTypeId, HirTypeDecl>,
    state: &mut LayoutState,
    diagnostics: &mut DiagnosticSink,
    root_span: &Span,
    depth: usize,
) -> Option<(usize, usize)> {
    match declaration.kind {
        TypeDeclKind::Struct => {
            let mut layouts = Vec::with_capacity(declaration.fields.len());
            for field in &declaration.fields {
                layouts.push(type_layout(
                    field.ty,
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
            let mut payload_size = 0usize;
            let mut payload_align = 1usize;
            for variant in &declaration.variants {
                let mut fields = Vec::with_capacity(variant.payload.len());
                for field in &variant.payload {
                    fields.push(type_layout(
                        *field,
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
    }
}

fn type_layout(
    ty: Type,
    types: &TypeTable,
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
    let layout = match types.kind(ty) {
        TypeKind::Error => return None,
        TypeKind::Unit => (0, 1),
        TypeKind::Bool => (1, 1),
        TypeKind::Integer { bits, .. } | TypeKind::Float { bits } => {
            let size = (*bits as usize) / 8;
            (size, size)
        }
        TypeKind::Tuple(elements) => {
            let mut layouts = Vec::with_capacity(elements.len());
            for element in elements {
                layouts.push(type_layout(
                    *element,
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
            *payload,
            types,
            declarations,
            state,
            diagnostics,
            root_span,
            depth + 1,
        )?)?,
        TypeKind::Result(ok, error) => {
            let ok = type_layout(
                *ok,
                types,
                declarations,
                state,
                diagnostics,
                root_span,
                depth + 1,
            )?;
            let error = type_layout(
                *error,
                types,
                declarations,
                state,
                diagnostics,
                root_span,
                depth + 1,
            )?;
            tagged_layout(ok.0.max(error.0), ok.1.max(error.1))?
        }
        TypeKind::Nominal { declaration, .. } => nominal_layout(
            *declaration,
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
