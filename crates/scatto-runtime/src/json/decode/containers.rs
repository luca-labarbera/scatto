use super::super::{ErrorKind, JSON_MAX_NODES};
use crate::{
    GC_MAX_ALLOCATION, KEY_KIND_STRING, OBJECT_KIND_ARRAY, OBJECT_KIND_MAP, align_up,
    allocate_array, allocate_map, array_layout, array_payload_size, map_geometry_with_layout,
    map_layout, map_rebuild_table, runtime_failure, table_capacity_for, validate_object_descriptor,
};

#[derive(Clone, Copy, Debug)]
pub(super) struct ArrayParts {
    pub(super) pointer: usize,
    pub(super) data_offset: usize,
    pub(super) stride: usize,
    pub(super) payload_size: usize,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct MapParts {
    pub(super) pointer: usize,
    pub(super) entries_offset: usize,
    pub(super) stride: usize,
    pub(super) value_offset: usize,
    pub(super) payload_size: usize,
    layout: crate::MapLayout,
}

pub(super) fn allocate_array_parts(
    descriptor: usize,
    length: usize,
    child_size: usize,
    remaining: usize,
) -> Result<ArrayParts, ErrorKind> {
    let descriptor = validate_object_descriptor(descriptor);
    if descriptor.kind != OBJECT_KIND_ARRAY {
        runtime_failure("scatto runtime: JSON decode expected an Array descriptor\n");
    }

    let (data_offset, element_size, _, stride) = array_layout(descriptor);
    if element_size != child_size {
        runtime_failure("scatto runtime: JSON decode Array child size mismatch\n");
    }

    let payload_size = array_payload_size(data_offset, length, stride).ok_or(ErrorKind::Limit)?;
    if payload_size > GC_MAX_ALLOCATION.min(remaining) {
        return Err(ErrorKind::Limit);
    }

    let pointer = allocate_array(descriptor, length);
    Ok(ArrayParts {
        pointer,
        data_offset,
        stride,
        payload_size,
    })
}

pub(super) fn allocate_map_parts(
    descriptor: usize,
    length: usize,
    child_size: usize,
    remaining: usize,
) -> Result<MapParts, ErrorKind> {
    let descriptor = validate_object_descriptor(descriptor);
    if descriptor.kind != OBJECT_KIND_MAP {
        runtime_failure("scatto runtime: JSON decode expected a Map descriptor\n");
    }

    let layout = map_layout(descriptor);
    let (entries_offset, value_offset, stride, key_kind, value_size) = layout;
    if key_kind != KEY_KIND_STRING {
        runtime_failure("scatto runtime: JSON decode Map keys must be String\n");
    }
    if value_size != child_size {
        runtime_failure("scatto runtime: JSON decode Map value size mismatch\n");
    }

    // At most one entry per parsed node. This also bounds the rounded table
    // capacity below u32::MAX before asking for the common native geometry.
    if length > JSON_MAX_NODES {
        return Err(ErrorKind::Limit);
    }
    let table_capacity = table_capacity_for(length);
    let entries_end = length
        .checked_mul(stride)
        .and_then(|bytes| entries_offset.checked_add(bytes))
        .ok_or(ErrorKind::Limit)?;
    let table_offset = align_up(entries_end, 4).ok_or(ErrorKind::Limit)?;
    let table_bytes = table_capacity
        .checked_mul(std::mem::size_of::<u32>())
        .ok_or(ErrorKind::Limit)?;
    let payload_size = table_offset
        .checked_add(table_bytes)
        .ok_or(ErrorKind::Limit)?;
    if payload_size > GC_MAX_ALLOCATION.min(remaining) {
        return Err(ErrorKind::Limit);
    }

    let pointer = allocate_map(descriptor, length);
    Ok(MapParts {
        pointer,
        entries_offset,
        stride,
        value_offset,
        payload_size,
        layout,
    })
}

pub(super) fn finish_map(parts: &MapParts) {
    let header = map_geometry_with_layout(parts.pointer, parts.payload_size, parts.layout);
    map_rebuild_table(parts.pointer, parts.payload_size, parts.layout, header);
}
