//! Atomic validation and default application for immutable TOML snapshots.
//!
//! The snapshot is decoded into a private, bounded tree, validated against a
//! typed schema, and encoded only after every rule succeeds. The input bytes
//! are never modified and no partially defaulted snapshot can escape.

use std::collections::BTreeMap;
use std::str;

use super::{
    Error as SnapshotError, MAX_PATH_BYTES, MAX_SNAPSHOT_BYTES, MAX_TABLE_DEPTH, SnapshotBuilder,
    SnapshotView, TAG_TABLE,
};

#[path = "toml_schema_spec.rs"]
mod spec;

/// A schema application failure. Paths are RFC 6901 pointers into either the
/// schema or the input document and are always bounded by `MAX_PATH_BYTES`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum SchemaError {
    Syntax(usize),
    InvalidSchema(String),
    Missing(String),
    WrongType(String),
    UnknownField(String),
    Limit,
    InvalidSnapshot,
}

/// Validates a TOML snapshot and returns a new snapshot with schema defaults.
///
/// Validation and defaulting happen on a private tree. Any failure discards
/// that tree and leaves `input` byte-for-byte unchanged.
pub(crate) fn apply_schema(input: &[u8], source: &str) -> Result<Vec<u8>, SchemaError> {
    let schema = spec::parse_schema(source)?;
    let view = SnapshotView::new(input).map_err(map_snapshot_error)?;
    let mut seen_nodes = allocate_flags(view.node_count)?;
    let mut seen_edges = allocate_flags(view.edge_count)?;
    let mut remaining_string_bytes = view.strings_length;

    let root_node = view.node(0).map_err(map_snapshot_error)?;
    if root_node.tag != TAG_TABLE {
        return Err(SchemaError::InvalidSnapshot);
    }
    let value = decode_node(
        &view,
        0,
        1,
        &mut seen_nodes,
        &mut seen_edges,
        &mut remaining_string_bytes,
    )?;
    if seen_nodes.iter().any(|visited| !visited) || seen_edges.iter().any(|visited| !visited) {
        return Err(SchemaError::InvalidSnapshot);
    }

    let mut root = match value {
        toml::Value::Table(table) => table,
        _ => return Err(SchemaError::InvalidSnapshot),
    };

    let trie = if schema.allow_unknown {
        None
    } else {
        let mut trie = RuleTrie::default();
        for rule in &schema.rules {
            insert_rule(&mut trie, rule)?;
        }
        Some(trie)
    };

    for rule in &schema.rules {
        match lookup_rule(&root, &rule.segments)? {
            RuleLookup::Present(value) => {
                if !rule.kind.matches(value) {
                    return Err(SchemaError::WrongType(rule.path.clone()));
                }
            }
            RuleLookup::Blocked(path) => return Err(SchemaError::WrongType(path)),
            RuleLookup::Missing => {
                if let Some(default) = &rule.default {
                    insert_default(&mut root, &rule.segments, default)?;
                } else if rule.required {
                    return Err(SchemaError::Missing(rule.path.clone()));
                }
            }
        }
    }

    if let Some(trie) = trie {
        let mut path = String::new();
        find_unknown(&root, &trie, &mut path)?;
    }

    let output_value = toml::Value::Table(root);
    let mut builder = SnapshotBuilder::new();
    let root_index = builder
        .write_value(&output_value, None, 1)
        .map_err(map_snapshot_error)?;
    if root_index != 0 {
        return Err(SchemaError::InvalidSnapshot);
    }
    let output = builder.finish().map_err(map_snapshot_error)?;
    if output.len() > MAX_SNAPSHOT_BYTES {
        return Err(SchemaError::Limit);
    }
    Ok(output)
}

fn map_snapshot_error(error: SnapshotError) -> SchemaError {
    match error {
        SnapshotError::Limit => SchemaError::Limit,
        SnapshotError::InvalidSnapshot => SchemaError::InvalidSnapshot,
        SnapshotError::Syntax(offset) => SchemaError::Syntax(offset),
        SnapshotError::InvalidPath => SchemaError::InvalidSnapshot,
    }
}

fn allocate_flags(count: usize) -> Result<Vec<bool>, SchemaError> {
    let mut flags = Vec::new();
    flags
        .try_reserve_exact(count)
        .map_err(|_| SchemaError::Limit)?;
    flags.resize(count, false);
    Ok(flags)
}

fn decode_node(
    view: &SnapshotView<'_>,
    index: usize,
    table_depth: usize,
    seen_nodes: &mut [bool],
    seen_edges: &mut [bool],
    remaining_string_bytes: &mut usize,
) -> Result<toml::Value, SchemaError> {
    let visited = seen_nodes
        .get_mut(index)
        .ok_or(SchemaError::InvalidSnapshot)?;
    if *visited {
        // A node may have only one parent. This also rejects cycles.
        return Err(SchemaError::InvalidSnapshot);
    }
    *visited = true;

    let node = view.node(index).map_err(map_snapshot_error)?;
    if node.tag != TAG_TABLE {
        return match view.value(node, table_depth).map_err(map_snapshot_error)? {
            super::Value::String(value) => {
                charge_string_bytes(remaining_string_bytes, value.len())?;
                let mut owned = String::new();
                owned
                    .try_reserve_exact(value.len())
                    .map_err(|_| SchemaError::Limit)?;
                owned.push_str(value);
                Ok(toml::Value::String(owned))
            }
            super::Value::Int(value) => Ok(toml::Value::Integer(value)),
            super::Value::Bool(value) => Ok(toml::Value::Boolean(value)),
            // The snapshot intentionally collapses arrays, floats and
            // datetimes to Other. Empty-array reconstruction preserves the
            // public getter behavior without inventing their old details.
            super::Value::Other => Ok(toml::Value::Array(Vec::new())),
        };
    }

    if table_depth == 0 || table_depth > MAX_TABLE_DEPTH {
        return Err(SchemaError::InvalidSnapshot);
    }
    let start = usize::try_from(node.child_start).map_err(|_| SchemaError::InvalidSnapshot)?;
    let count = usize::try_from(node.child_count).map_err(|_| SchemaError::InvalidSnapshot)?;
    let end = start
        .checked_add(count)
        .filter(|end| *end <= view.edge_count)
        .ok_or(SchemaError::InvalidSnapshot)?;

    let mut table = toml::Table::new();
    let mut previous_key: Option<&[u8]> = None;
    for edge_index in start..end {
        let edge_visited = seen_edges
            .get_mut(edge_index)
            .ok_or(SchemaError::InvalidSnapshot)?;
        if *edge_visited {
            return Err(SchemaError::InvalidSnapshot);
        }
        *edge_visited = true;

        let edge_offset = view
            .edges_offset
            .checked_add(
                edge_index
                    .checked_mul(super::EDGE_SIZE)
                    .ok_or(SchemaError::InvalidSnapshot)?,
            )
            .ok_or(SchemaError::InvalidSnapshot)?;
        let child_index =
            usize::try_from(super::read_u32(view.bytes, edge_offset).map_err(map_snapshot_error)?)
                .map_err(|_| SchemaError::InvalidSnapshot)?;
        if child_index == 0 {
            return Err(SchemaError::InvalidSnapshot);
        }
        let child_node = view.node(child_index).map_err(map_snapshot_error)?;
        let key_offset =
            usize::try_from(child_node.key_offset).map_err(|_| SchemaError::InvalidSnapshot)?;
        let key_length =
            usize::try_from(child_node.key_length).map_err(|_| SchemaError::InvalidSnapshot)?;
        let key_bytes = view
            .string_bytes(key_offset, key_length)
            .map_err(map_snapshot_error)?;
        charge_string_bytes(remaining_string_bytes, key_bytes.len())?;
        let key = str::from_utf8(key_bytes).map_err(|_| SchemaError::InvalidSnapshot)?;
        if previous_key.is_some_and(|previous| previous >= key_bytes) {
            return Err(SchemaError::InvalidSnapshot);
        }
        previous_key = Some(key_bytes);

        let child_depth = if child_node.tag == TAG_TABLE {
            table_depth
                .checked_add(1)
                .filter(|depth| *depth <= MAX_TABLE_DEPTH)
                .ok_or(SchemaError::InvalidSnapshot)?
        } else {
            table_depth
        };
        let child_value = decode_node(
            view,
            child_index,
            child_depth,
            seen_nodes,
            seen_edges,
            remaining_string_bytes,
        )?;
        if table.insert(copy_string(key)?, child_value).is_some() {
            return Err(SchemaError::InvalidSnapshot);
        }
    }
    Ok(toml::Value::Table(table))
}

fn charge_string_bytes(remaining: &mut usize, bytes: usize) -> Result<(), SchemaError> {
    *remaining = remaining
        .checked_sub(bytes)
        .ok_or(SchemaError::InvalidSnapshot)?;
    Ok(())
}

fn copy_string(value: &str) -> Result<String, SchemaError> {
    let mut owned = String::new();
    owned
        .try_reserve_exact(value.len())
        .map_err(|_| SchemaError::Limit)?;
    owned.push_str(value);
    Ok(owned)
}

#[derive(Default)]
struct RuleTrie<'a> {
    leaf: bool,
    children: BTreeMap<&'a str, RuleTrie<'a>>,
}

fn insert_rule<'a>(root: &mut RuleTrie<'a>, rule: &'a spec::Rule) -> Result<(), SchemaError> {
    if rule.segments.is_empty() || rule.segments.len() > MAX_TABLE_DEPTH {
        return Err(SchemaError::InvalidSchema(rule.path.clone()));
    }
    let mut current = root;
    for segment in &rule.segments {
        if current.leaf {
            return Err(SchemaError::InvalidSchema(rule.path.clone()));
        }
        current = current.children.entry(segment.as_str()).or_default();
    }
    if current.leaf || !current.children.is_empty() {
        return Err(SchemaError::InvalidSchema(rule.path.clone()));
    }
    current.leaf = true;
    Ok(())
}

enum RuleLookup<'a> {
    Missing,
    Blocked(String),
    Present(&'a toml::Value),
}

fn lookup_rule<'a>(
    root: &'a toml::Table,
    segments: &[String],
) -> Result<RuleLookup<'a>, SchemaError> {
    let mut path = String::new();
    let mut table = root;
    for (index, segment) in segments.iter().enumerate() {
        let Some(value) = table.get(segment) else {
            return Ok(RuleLookup::Missing);
        };
        push_path_segment(&mut path, segment)?;
        if index + 1 == segments.len() {
            return Ok(RuleLookup::Present(value));
        }
        match value.as_table() {
            Some(child) => table = child,
            None => return Ok(RuleLookup::Blocked(path)),
        }
    }
    Err(SchemaError::InvalidSnapshot)
}

fn insert_default(
    root: &mut toml::Table,
    segments: &[String],
    default: &toml::Value,
) -> Result<(), SchemaError> {
    let (leaf, parents) = segments
        .split_last()
        .ok_or_else(|| SchemaError::InvalidSchema(String::new()))?;
    let mut path = String::new();
    let mut table = root;
    for segment in parents {
        push_path_segment(&mut path, segment)?;
        let child = table
            .entry(segment.clone())
            .or_insert_with(|| toml::Value::Table(toml::Table::new()));
        table = match child {
            toml::Value::Table(child_table) => child_table,
            _ => return Err(SchemaError::WrongType(path)),
        };
    }
    table.insert(leaf.clone(), default.clone());
    Ok(())
}

fn find_unknown(
    table: &toml::Table,
    trie: &RuleTrie<'_>,
    path: &mut String,
) -> Result<(), SchemaError> {
    let mut entries: Vec<(&String, &toml::Value)> = Vec::new();
    entries
        .try_reserve_exact(table.len())
        .map_err(|_| SchemaError::Limit)?;
    entries.extend(table.iter());
    entries.sort_unstable_by(|(left, _), (right, _)| left.as_bytes().cmp(right.as_bytes()));

    for (key, child_value) in entries {
        let Some(child_trie) = trie.children.get(key.as_str()) else {
            let mut unknown_path = path.clone();
            push_path_segment(&mut unknown_path, key)?;
            return Err(SchemaError::UnknownField(unknown_path));
        };
        let original_len = path.len();
        push_path_segment(path, key)?;

        if let Some(child_table) = child_value.as_table() {
            if child_trie.leaf {
                return Err(SchemaError::WrongType(path.clone()));
            }
            if child_trie.children.is_empty() {
                return Err(SchemaError::UnknownField(path.clone()));
            }
            find_unknown(child_table, child_trie, path)?;
        } else if !child_trie.children.is_empty() {
            return Err(SchemaError::WrongType(path.clone()));
        } else if !child_trie.leaf {
            return Err(SchemaError::UnknownField(path.clone()));
        }
        path.truncate(original_len);
    }
    Ok(())
}

fn push_path_segment(path: &mut String, segment: &str) -> Result<(), SchemaError> {
    let escaped_length = segment.bytes().try_fold(0usize, |length, byte| {
        length.checked_add(if matches!(byte, b'~' | b'/') { 2 } else { 1 })
    });
    let new_length = path
        .len()
        .checked_add(1)
        .and_then(|length| length.checked_add(escaped_length?))
        .filter(|length| *length <= MAX_PATH_BYTES)
        .ok_or(SchemaError::Limit)?;
    path.try_reserve(new_length.saturating_sub(path.len()))
        .map_err(|_| SchemaError::Limit)?;
    path.push('/');
    for character in segment.chars() {
        match character {
            '~' => path.push_str("~0"),
            '/' => path.push_str("~1"),
            other => path.push(other),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema(source: &str) -> String {
        source.to_owned()
    }

    fn applied(input: &str, source: &str) -> Result<Vec<u8>, SchemaError> {
        let snapshot = super::super::parse(input).expect("valid test TOML");
        apply_schema(&snapshot, source)
    }

    #[test]
    fn applies_nested_defaults_atomically_without_mutating_the_input() {
        let input = super::super::parse("name = \"demo\"\n[server]\nport = 8080\n").unwrap();
        let before = input.clone();
        let schema = schema(
            r#"
unknown = "reject"
[[fields]]
path = "/server/port"
kind = "int"
[[fields]]
path = "/server/enabled"
kind = "bool"
required = false
default = true
[[fields]]
path = "/name"
kind = "string"
"#,
        );

        let output = apply_schema(&input, &schema).unwrap();
        assert_eq!(input, before);
        assert_eq!(super::super::lookup(&input, "/server/enabled"), Ok(None));
        assert_eq!(
            super::super::lookup(&output, "/server/port"),
            Ok(Some(super::super::Value::Int(8080)))
        );
        assert_eq!(
            super::super::lookup(&output, "/server/enabled"),
            Ok(Some(super::super::Value::Bool(true)))
        );
        assert_eq!(
            super::super::lookup(&output, "/name"),
            Ok(Some(super::super::Value::String("demo")))
        );
    }

    #[test]
    fn creates_missing_parent_tables_only_for_defaults() {
        let output = applied(
            "",
            r#"
fields = [
  { path = "/server/port", kind = "int", default = 8080 },
  { path = "/optional/name", kind = "string", required = false },
]
"#,
        )
        .unwrap();
        assert_eq!(
            super::super::lookup(&output, "/server/port"),
            Ok(Some(super::super::Value::Int(8080)))
        );
        assert_eq!(super::super::lookup(&output, "/optional"), Ok(None));
    }

    #[test]
    fn never_overwrites_present_values_and_reports_wrong_types_exactly() {
        let output = applied(
            "port = 9000\n",
            "[[fields]]\npath = \"/port\"\nkind = \"int\"\ndefault = 80\n",
        )
        .unwrap();
        assert_eq!(
            super::super::lookup(&output, "/port"),
            Ok(Some(super::super::Value::Int(9000)))
        );

        assert_eq!(
            applied(
                "port = \"eighty\"\n",
                "[[fields]]\npath = \"/port\"\nkind = \"int\"\ndefault = 80\n",
            ),
            Err(SchemaError::WrongType("/port".into()))
        );
        assert_eq!(
            applied(
                "server = \"disabled\"\n",
                "[[fields]]\npath = \"/server/port\"\nkind = \"int\"\n",
            ),
            Err(SchemaError::WrongType("/server".into()))
        );
    }

    #[test]
    fn a_later_validation_error_discards_earlier_defaults() {
        let input = super::super::parse("wrong = \"value\"\n").unwrap();
        let before = input.clone();
        let schema = r#"
fields = [
  { path = "/added", kind = "bool", default = true },
  { path = "/wrong", kind = "int" },
]
"#;

        assert_eq!(
            apply_schema(&input, schema),
            Err(SchemaError::WrongType("/wrong".into()))
        );
        assert_eq!(input, before);
        assert_eq!(super::super::lookup(&input, "/added"), Ok(None));
    }

    #[test]
    fn reports_missing_required_fields_in_schema_order() {
        assert_eq!(
            applied(
                "",
                r#"
fields = [
  { path = "/first", kind = "string" },
  { path = "/second", kind = "int" },
]
"#,
            ),
            Err(SchemaError::Missing("/first".into()))
        );
    }

    #[test]
    fn rejects_unknown_fields_deterministically_including_empty_tables() {
        assert_eq!(
            applied("[zeta]\n[alpha]\n", "fields = []\n",),
            Err(SchemaError::UnknownField("/alpha".into()))
        );
        assert_eq!(
            applied(
                "[server]\nport = 8080\nextra = true\n",
                "[[fields]]\npath = \"/server/port\"\nkind = \"int\"\n",
            ),
            Err(SchemaError::UnknownField("/server/extra".into()))
        );
    }

    #[test]
    fn allow_unknown_preserves_other_values_observably() {
        let output = applied(
            "items = [1, 2]\nratio = 1.5\n[extra]\nleaf = 7\n",
            "unknown = \"allow\"\nfields = []\n",
        )
        .unwrap();
        assert_eq!(
            super::super::lookup(&output, "/items"),
            Ok(Some(super::super::Value::Other))
        );
        assert_eq!(
            super::super::lookup(&output, "/ratio"),
            Ok(Some(super::super::Value::Other))
        );
        assert_eq!(
            super::super::lookup(&output, "/extra/leaf"),
            Ok(Some(super::super::Value::Int(7)))
        );
    }

    #[test]
    fn schema_paths_use_exact_rfc6901_decoding() {
        let output = applied(
            "\"/a~b\" = \"escaped\"\n\"\" = \"empty\"\n",
            r#"
fields = [
  { path = "/~1a~0b", kind = "string" },
  { path = "/", kind = "string" },
]
"#,
        )
        .unwrap();
        assert_eq!(
            super::super::lookup(&output, "/~1a~0b"),
            Ok(Some(super::super::Value::String("escaped")))
        );
        assert_eq!(
            super::super::lookup(&output, "/"),
            Ok(Some(super::super::Value::String("empty")))
        );
    }

    #[test]
    fn rejects_corrupt_snapshot_graphs_and_oversized_error_paths() {
        let mut cyclic = super::super::parse("value = true\n").unwrap();
        let edges_offset = super::super::read_u32(&cyclic, 24).unwrap() as usize;
        cyclic[edges_offset..edges_offset + 4].copy_from_slice(&0_u32.to_le_bytes());
        assert_eq!(
            apply_schema(&cyclic, "fields = []\n"),
            Err(SchemaError::InvalidSnapshot)
        );

        let mut repeated = super::super::parse("a = true\nb = false\n").unwrap();
        let edges_offset = super::super::read_u32(&repeated, 24).unwrap() as usize;
        let first_child = super::super::read_u32(&repeated, edges_offset).unwrap();
        repeated
            [edges_offset + super::super::EDGE_SIZE..edges_offset + 2 * super::super::EDGE_SIZE]
            .copy_from_slice(&first_child.to_le_bytes());
        assert_eq!(
            apply_schema(&repeated, "fields = []\n"),
            Err(SchemaError::InvalidSnapshot)
        );

        let mut amplified = super::super::parse("a = \"x\"\nb = \"y\"\n").unwrap();
        let nodes_offset = super::super::read_u32(&amplified, 16).unwrap() as usize;
        let second_node = nodes_offset + 2 * super::super::NODE_SIZE;
        // Make the second scalar point at a valid three-byte pool region,
        // causing copied key/value bytes to exceed the declared pool length.
        amplified[second_node + 20..second_node + 24].copy_from_slice(&1_u32.to_le_bytes());
        amplified[second_node + 24..second_node + 32].copy_from_slice(&3_u64.to_le_bytes());
        assert_eq!(
            apply_schema(&amplified, "fields = []\n"),
            Err(SchemaError::InvalidSnapshot)
        );

        let long_key = format!("{} = true\n", "x".repeat(MAX_PATH_BYTES));
        assert_eq!(applied(&long_key, "fields = []\n"), Err(SchemaError::Limit));
    }
}
