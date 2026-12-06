//! Checked views over the native Array and Map representations used by the
//! typed JSON encoder.
//!
//! The caller must keep the original container rooted for the lifetime of a
//! view and must not perform managed allocations while using returned key
//! slices or native ranges. The encoder's synchronous runtime entrypoint
//! satisfies this by traversing the rooted input without allocating managed
//! objects. Native output-buffer allocations do not trigger Scatto GC.

use std::ptr;

use crate::{
    GC_MAX_ALLOCATION, KEY_KIND_STRING, OBJECT_KIND_ARRAY, OBJECT_KIND_MAP, OBJECT_KIND_STRING,
    ObjectDescriptor, array_header_with_size, array_payload_size, map_entry_capacity,
    map_geometry_with_layout, map_layout, map_payload_size, map_table_bounds, object_view,
    runtime_failure, table_capacity_for, validate_text_object,
};

/// A checked view of an Array's initialized logical elements.
pub(super) struct Array {
    pointer: usize,
    payload_size: usize,
    length: usize,
    data_offset: usize,
    element_size: usize,
    stride: usize,
}

/// A checked view of a String-keyed Map's initialized entries, in insertion
/// order.
pub(super) struct Map {
    pointer: usize,
    payload_size: usize,
    length: usize,
    entries_offset: usize,
    value_offset: usize,
    stride: usize,
    value_size: usize,
}

/// Validates a live managed Array and its exact compiler-emitted descriptor.
///
/// `pointer` must remain rooted while the returned view is used. Do not trigger
/// managed allocation while using an element range returned by this view.
pub(super) fn array(pointer: usize, descriptor: usize, child_size: usize) -> Array {
    let view = checked_container_view(pointer, descriptor, OBJECT_KIND_ARRAY);
    let (header, data_offset, element_size, stride) =
        array_header_with_size(pointer, view.payload_size, view.descriptor);
    if element_size != child_size || element_size > stride {
        runtime_failure("scatto runtime: JSON encode Array child size mismatch\n");
    }
    Array {
        pointer,
        payload_size: view.payload_size,
        length: header.length,
        data_offset,
        element_size,
        stride,
    }
}

impl Array {
    pub(super) fn len(&self) -> usize {
        self.length
    }

    /// Returns the element's logical native bytes, excluding descriptor
    /// padding. The caller must only read these bytes while the source Array
    /// remains rooted and without triggering managed allocation.
    pub(super) fn element(&self, index: usize) -> (usize, usize) {
        if index >= self.length {
            runtime_failure("scatto runtime: JSON encode Array index exceeds length\n");
        }
        let address = self
            .pointer
            .checked_add(self.data_offset)
            .and_then(|base| {
                index
                    .checked_mul(self.stride)
                    .and_then(|offset| base.checked_add(offset))
            })
            .unwrap_or_else(|| {
                runtime_failure("scatto runtime: JSON encode Array offset overflow\n")
            });
        let end = address.checked_add(self.element_size).unwrap_or_else(|| {
            runtime_failure("scatto runtime: JSON encode Array range overflow\n")
        });
        let payload_end = self
            .pointer
            .checked_add(self.payload_size)
            .unwrap_or_else(|| {
                runtime_failure("scatto runtime: JSON encode Array bounds overflow\n")
            });
        if end > payload_end {
            runtime_failure("scatto runtime: JSON encode Array element exceeds object\n");
        }
        (address, self.element_size)
    }

    /// Returns the exact logical Array payload size without retaining unused
    /// capacity from the source object.
    pub(super) fn decoded_payload_size(&self) -> Option<usize> {
        array_payload_size(self.data_offset, self.length, self.stride).filter(|size| {
            *size <= GC_MAX_ALLOCATION && self.length <= super::super::JSON_MAX_NODES
        })
    }
}

/// Validates a live managed Map, its exact compiler-emitted descriptor, and
/// its String key layout.
///
/// `pointer` must remain rooted while the returned view is used. Do not trigger
/// managed allocation while using returned key slices or value ranges.
pub(super) fn map(pointer: usize, descriptor: usize, child_size: usize) -> Map {
    let view = checked_container_view(pointer, descriptor, OBJECT_KIND_MAP);
    let layout = map_layout(view.descriptor);
    let (entries_offset, value_offset, stride, key_kind, value_size) = layout;
    if key_kind != KEY_KIND_STRING {
        runtime_failure("scatto runtime: JSON encode Map keys must be String\n");
    }
    if value_size != child_size {
        runtime_failure("scatto runtime: JSON encode Map child size mismatch\n");
    }

    let header = map_geometry_with_layout(pointer, view.payload_size, layout);
    let _ = map_table_bounds(pointer, view.payload_size, &header);
    let entry_capacity = map_entry_capacity(&header);
    if header.length > entry_capacity || header.table_capacity != table_capacity_for(entry_capacity)
    {
        runtime_failure("scatto runtime: invalid JSON encode Map geometry\n");
    }
    let entries_end = header
        .length
        .checked_mul(stride)
        .and_then(|bytes| entries_offset.checked_add(bytes))
        .unwrap_or_else(|| runtime_failure("scatto runtime: JSON encode Map entries overflow\n"));
    let value_end = value_offset
        .checked_add(value_size)
        .unwrap_or_else(|| runtime_failure("scatto runtime: JSON encode Map value overflow\n"));
    if entries_end > header.table_offset || entries_end > view.payload_size || value_end > stride {
        runtime_failure("scatto runtime: JSON encode Map entries exceed object geometry\n");
    }

    Map {
        pointer,
        payload_size: view.payload_size,
        length: header.length,
        entries_offset,
        value_offset,
        stride,
        value_size,
    }
}

impl Map {
    pub(super) fn len(&self) -> usize {
        self.length
    }

    /// Returns a String key borrowed from the Map and a native value byte
    /// range, excluding any entry padding. Keep the Map rooted and avoid
    /// managed allocation until both are consumed.
    pub(super) fn entry(&self, index: usize) -> (&[u8], (usize, usize)) {
        if index >= self.length {
            runtime_failure("scatto runtime: JSON encode Map index exceeds length\n");
        }
        let entry_offset = index
            .checked_mul(self.stride)
            .and_then(|offset| self.entries_offset.checked_add(offset))
            .unwrap_or_else(|| {
                runtime_failure("scatto runtime: JSON encode Map offset overflow\n")
            });
        let entry_end = entry_offset
            .checked_add(self.stride)
            .unwrap_or_else(|| runtime_failure("scatto runtime: JSON encode Map range overflow\n"));
        if entry_end > self.payload_size {
            runtime_failure("scatto runtime: JSON encode Map entry exceeds object\n");
        }
        let entry = self.pointer.checked_add(entry_offset).unwrap_or_else(|| {
            runtime_failure("scatto runtime: JSON encode Map entry address overflow\n")
        });
        // SAFETY: construction validated the Map geometry, and `index < len`
        // selects an initialized key word within the checked entry stride.
        let key_pointer = unsafe { ptr::read_unaligned(entry as *const usize) };
        let key = validate_text_object(key_pointer, OBJECT_KIND_STRING);
        let value_address = entry.checked_add(self.value_offset).unwrap_or_else(|| {
            runtime_failure("scatto runtime: JSON encode Map value address overflow\n")
        });
        let value_end = value_address
            .checked_add(self.value_size)
            .unwrap_or_else(|| {
                runtime_failure("scatto runtime: JSON encode Map value range overflow\n")
            });
        let entry_address_end = entry.checked_add(self.stride).unwrap_or_else(|| {
            runtime_failure("scatto runtime: JSON encode Map entry end overflow\n")
        });
        let payload_end = self
            .pointer
            .checked_add(self.payload_size)
            .unwrap_or_else(|| {
                runtime_failure("scatto runtime: JSON encode Map bounds overflow\n")
            });
        if entry_address_end > payload_end || value_end > entry_address_end {
            runtime_failure("scatto runtime: JSON encode Map value exceeds entry\n");
        }
        (key, (value_address, self.value_size))
    }

    /// Returns the exact tight Map payload size for the logical entries,
    /// excluding spare source entry capacity.
    pub(super) fn decoded_payload_size(&self) -> Option<usize> {
        map_payload_size(self.entries_offset, self.stride, self.length).filter(|size| {
            *size <= GC_MAX_ALLOCATION && self.length <= super::super::JSON_MAX_NODES
        })
    }
}

fn checked_container_view(
    pointer: usize,
    descriptor: usize,
    expected_kind: u16,
) -> crate::ObjectView {
    let view = object_view(pointer);
    if view.descriptor as *const ObjectDescriptor as usize != descriptor {
        runtime_failure("scatto runtime: JSON encode container descriptor mismatch\n");
    }
    if view.descriptor.kind != expected_kind {
        runtime_failure("scatto runtime: JSON encode container kind mismatch\n");
    }
    view
}
