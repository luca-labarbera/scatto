use std::collections::HashMap;
use std::str;

use super::super::{
    ErrorKind, FlatNode, JSON_MAX_NODES, JSON_MAX_PATH_BYTES, JSON_NODE_ARRAY, JSON_NODE_OBJECT,
    JSON_NODE_STRING, JsonDocument, JsonFailure, runtime_failure,
};

/// Returns document child indexes for the requested record fields, in schema order.
/// Missing fields are left as `None`; records require them, while tagged variants
/// may allow the `value` member to be absent.
pub(super) fn record_members(
    document: &JsonDocument,
    index: u32,
    names: &[&[u8]],
    ignore_unknown: bool,
) -> Result<Vec<Option<u32>>, JsonFailure> {
    let node = document.node(index);
    if node.tag != JSON_NODE_OBJECT {
        return Err(wrong_type(document, index));
    }
    if names.len() > JSON_MAX_NODES {
        return Err(limit_failure());
    }

    let mut schema_indexes = HashMap::new();
    schema_indexes
        .try_reserve(names.len())
        .map_err(|_| limit_failure())?;
    for (field_index, name) in names.iter().enumerate() {
        if schema_indexes.insert(*name, field_index).is_some() {
            runtime_failure("scatto runtime: duplicate field in JSON decoder schema\n");
        }
    }

    let mut members = Vec::new();
    members
        .try_reserve(names.len())
        .map_err(|_| limit_failure())?;
    members.resize(names.len(), None);

    for entry_index in 0..document.object_len(node) {
        let (key, child) = document
            .object_entry(node, entry_index)
            .unwrap_or_else(|| runtime_failure("scatto runtime: JSON object entry missing\n"));
        let Some(&field_index) = schema_indexes.get(key) else {
            if ignore_unknown {
                continue;
            }
            return Err(wrong_type(document, child));
        };
        let slot = members.get_mut(field_index).unwrap_or_else(|| {
            runtime_failure("scatto runtime: JSON decoder field index out of range\n")
        });
        if slot.replace(child).is_some() {
            return Err(JsonFailure::new(
                ErrorKind::DuplicateKey,
                document.path(child)?,
            ));
        }
    }

    Ok(members)
}

/// Builds the RFC 6901 path for a required member that is absent from an object.
pub(super) fn missing_field(document: &JsonDocument, index: u32, key: &[u8]) -> JsonFailure {
    let mut path = match document.path(index) {
        Ok(path) => path,
        Err(failure) => return failure,
    };
    let Ok(key_text) = str::from_utf8(key) else {
        runtime_failure("scatto runtime: JSON decoder field name is not valid UTF-8\n");
    };

    let mut child_path_len = 1usize;
    for character in key_text.chars() {
        let escaped_len = match character {
            '~' | '/' => 2,
            _ => character.len_utf8(),
        };
        let Some(next_len) = child_path_len.checked_add(escaped_len) else {
            return limit_failure();
        };
        child_path_len = next_len;
    }
    let Some(total_len) = path.len().checked_add(child_path_len) else {
        return limit_failure();
    };
    if total_len > JSON_MAX_PATH_BYTES || path.try_reserve(child_path_len).is_err() {
        return limit_failure();
    }

    super::super::push_key(&mut path, key);
    JsonFailure::new(ErrorKind::MissingField, path)
}

/// Returns `WrongType` at the selected JSON value's RFC 6901 path.
pub(super) fn wrong_type(document: &JsonDocument, index: u32) -> JsonFailure {
    match document.path(index) {
        Ok(path) => JsonFailure::new(ErrorKind::WrongType, path),
        Err(failure) => failure,
    }
}

/// Reads the tagged shape used for Scatto enums and `Result` values.
/// Unknown object members are rejected by `record_members`; the decoder validates
/// whether the selected tag permits an absent or requires a present `value`.
pub(super) fn tagged(
    document: &JsonDocument,
    index: u32,
    ignore_unknown: bool,
) -> Result<(u32, Option<u32>), JsonFailure> {
    let members = record_members(document, index, &[b"tag", b"value"], ignore_unknown)?;
    let tag = members
        .first()
        .copied()
        .flatten()
        .ok_or_else(|| missing_field(document, index, b"tag"))?;
    if document.node(tag).tag != JSON_NODE_STRING {
        return Err(wrong_type(document, tag));
    }
    let value = members.get(1).copied().flatten();
    Ok((tag, value))
}

/// Validates a JSON array used for a tuple or enum payload.
/// `length` requests an exact tuple/variant arity; `None` accepts any array length.
pub(super) fn sequence(
    document: &JsonDocument,
    index: u32,
    length: Option<usize>,
) -> Result<FlatNode, JsonFailure> {
    let node = document.node(index);
    if node.tag != JSON_NODE_ARRAY {
        return Err(wrong_type(document, index));
    }
    let actual_length = usize::try_from(node.ref_count).map_err(|_| limit_failure())?;
    if length.is_some_and(|expected| expected != actual_length) {
        return Err(wrong_type(document, index));
    }

    Ok(node)
}

fn limit_failure() -> JsonFailure {
    JsonFailure::new(ErrorKind::Limit, "")
}
