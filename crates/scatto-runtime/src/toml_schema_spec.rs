//! Parser for bounded `std.toml.apply_schema` declarations.

use std::str::FromStr;

use crate::toml_core::{MAX_PATH_BYTES, MAX_SCHEMA_BYTES};

use super::SchemaError;

const MAX_RULES: usize = 1_024;
const MAX_POINTER_SEGMENTS: usize = 32;

#[derive(Debug)]
pub(super) struct Schema {
    pub(super) allow_unknown: bool,
    pub(super) rules: Vec<Rule>,
}

#[derive(Debug)]
pub(super) struct Rule {
    pub(super) path: String,
    pub(super) segments: Vec<String>,
    pub(super) kind: Kind,
    pub(super) default: Option<toml::Value>,
    pub(super) required: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Kind {
    String,
    Int,
    Bool,
}

impl Kind {
    pub(super) fn matches(&self, value: &toml::Value) -> bool {
        matches!(
            (self, value),
            (Self::String, toml::Value::String(_))
                | (Self::Int, toml::Value::Integer(_))
                | (Self::Bool, toml::Value::Boolean(_))
        )
    }
}

/// Parses the strict TOML schema document without retaining source text.
pub(super) fn parse_schema(source: &str) -> Result<Schema, SchemaError> {
    if source.len() > MAX_SCHEMA_BYTES {
        return Err(SchemaError::Limit);
    }

    let document = toml::Table::from_str(source).map_err(|error| {
        SchemaError::Syntax(error.span().map_or(0, |span| span.start.min(source.len())))
    })?;

    if let Some(key) = document
        .keys()
        .filter(|key| key.as_str() != "unknown" && key.as_str() != "fields")
        .min_by(|left, right| left.as_bytes().cmp(right.as_bytes()))
    {
        return Err(SchemaError::InvalidSchema(root_property_path(key)?));
    }

    let allow_unknown = match document.get("unknown") {
        None => false,
        Some(toml::Value::String(value)) if value == "reject" => false,
        Some(toml::Value::String(value)) if value == "allow" => true,
        Some(_) => return Err(invalid_schema("/unknown")),
    };

    let fields = match document.get("fields") {
        Some(toml::Value::Array(fields)) => fields,
        Some(_) => return Err(invalid_schema("/fields")),
        None => return Err(invalid_schema("/fields")),
    };
    if fields.len() > MAX_RULES {
        return Err(SchemaError::Limit);
    }

    let mut rules = Vec::new();
    rules
        .try_reserve_exact(fields.len())
        .map_err(|_| SchemaError::Limit)?;

    for (index, field) in fields.iter().enumerate() {
        let field = match field {
            toml::Value::Table(field) => field,
            _ => return Err(invalid_schema(&field_path(index, ""))),
        };

        if let Some(key) = field
            .keys()
            .filter(|key| !matches!(key.as_str(), "path" | "kind" | "required" | "default"))
            .min_by(|left, right| left.as_bytes().cmp(right.as_bytes()))
        {
            let parent = field_path(index, "");
            return Err(SchemaError::InvalidSchema(property_path(&parent, key)?));
        }

        let path = match field.get("path") {
            Some(toml::Value::String(path)) => path,
            _ => return Err(invalid_schema(&field_path(index, "path"))),
        };
        let segments = parse_pointer(path, index)?;

        let kind = match field.get("kind") {
            Some(toml::Value::String(kind)) => {
                parse_kind(kind).ok_or_else(|| invalid_schema(&field_path(index, "kind")))?
            }
            _ => return Err(invalid_schema(&field_path(index, "kind"))),
        };

        let required = match field.get("required") {
            None => true,
            Some(toml::Value::Boolean(required)) => *required,
            Some(_) => return Err(invalid_schema(&field_path(index, "required"))),
        };

        let default = match field.get("default") {
            None => None,
            Some(value) if kind.matches(value) => Some(value.clone()),
            Some(_) => return Err(invalid_schema(&field_path(index, "default"))),
        };

        rules.push(Rule {
            path: path.clone(),
            segments,
            kind,
            default,
            required,
        });
    }

    reject_overlapping_paths(&rules)?;

    Ok(Schema {
        allow_unknown,
        rules,
    })
}

fn parse_kind(value: &str) -> Option<Kind> {
    match value {
        "string" => Some(Kind::String),
        "int" => Some(Kind::Int),
        "bool" => Some(Kind::Bool),
        _ => None,
    }
}

fn parse_pointer(path: &str, rule_index: usize) -> Result<Vec<String>, SchemaError> {
    if path.len() > MAX_PATH_BYTES {
        return Err(SchemaError::Limit);
    }
    if !path.starts_with('/') {
        return Err(invalid_schema(&field_path(rule_index, "path")));
    }

    let segment_count = path.bytes().filter(|byte| *byte == b'/').count();
    if segment_count > MAX_POINTER_SEGMENTS {
        return Err(SchemaError::Limit);
    }

    let mut segments = Vec::new();
    segments
        .try_reserve_exact(segment_count)
        .map_err(|_| SchemaError::Limit)?;
    for encoded in path[1..].split('/') {
        segments.push(decode_pointer_segment(encoded, rule_index)?);
    }
    Ok(segments)
}

fn decode_pointer_segment(encoded: &str, rule_index: usize) -> Result<String, SchemaError> {
    let bytes = encoded.as_bytes();
    let mut decoded = Vec::new();
    decoded
        .try_reserve_exact(bytes.len())
        .map_err(|_| SchemaError::Limit)?;

    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'~' {
            decoded.push(bytes[index]);
            index += 1;
            continue;
        }

        match bytes.get(index + 1) {
            Some(b'0') => decoded.push(b'~'),
            Some(b'1') => decoded.push(b'/'),
            _ => return Err(invalid_schema(&field_path(rule_index, "path"))),
        }
        index += 2;
    }

    String::from_utf8(decoded).map_err(|_| invalid_schema(&field_path(rule_index, "path")))
}

fn reject_overlapping_paths(rules: &[Rule]) -> Result<(), SchemaError> {
    let mut order = Vec::new();
    order
        .try_reserve_exact(rules.len())
        .map_err(|_| SchemaError::Limit)?;
    order.extend(0..rules.len());
    order.sort_unstable_by(|left, right| rules[*left].segments.cmp(&rules[*right].segments));

    for pair in order.windows(2) {
        let left_index = pair[0];
        let right_index = pair[1];
        let left = &rules[left_index].segments;
        let right = &rules[right_index].segments;

        if left == right {
            return Err(invalid_schema(&field_path(
                left_index.max(right_index),
                "path",
            )));
        }
        if right.len() > left.len() && right.starts_with(left) {
            return Err(invalid_schema(&field_path(right_index, "path")));
        }
    }
    Ok(())
}

fn invalid_schema(path: &str) -> SchemaError {
    SchemaError::InvalidSchema(path.to_owned())
}

fn field_path(index: usize, property: &str) -> String {
    if property.is_empty() {
        format!("/fields/{index}")
    } else {
        format!("/fields/{index}/{property}")
    }
}

fn root_property_path(property: &str) -> Result<String, SchemaError> {
    property_path("", property)
}

fn property_path(parent: &str, property: &str) -> Result<String, SchemaError> {
    let escaped_extra = property.bytes().try_fold(0usize, |length, byte| {
        length.checked_add(if matches!(byte, b'~' | b'/') { 2 } else { 1 })
    });
    let Some(length) =
        escaped_extra.and_then(|length| parent.len().checked_add(1)?.checked_add(length))
    else {
        return Err(SchemaError::Limit);
    };

    // Error paths are bounded too. If an unknown key is exceptionally large,
    // identify its containing table instead of retaining the key text.
    if length > MAX_PATH_BYTES {
        return Ok(parent.to_owned());
    }

    let mut path = String::new();
    path.try_reserve_exact(length)
        .map_err(|_| SchemaError::Limit)?;
    path.push_str(parent);
    path.push('/');
    for character in property.chars() {
        match character {
            '~' => path.push_str("~0"),
            '/' => path.push_str("~1"),
            _ => path.push(character),
        }
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::{Kind, parse_schema};
    use crate::toml_core::{MAX_PATH_BYTES, MAX_SCHEMA_BYTES, SchemaError};

    fn invalid_path(source: &str) -> String {
        match parse_schema(source) {
            Err(SchemaError::InvalidSchema(path)) => path,
            Err(other) => panic!("expected InvalidSchema, got {other:?}"),
            Ok(_) => panic!("expected schema to be rejected"),
        }
    }

    fn limit(source: &str) {
        assert!(matches!(parse_schema(source), Err(SchemaError::Limit)));
    }

    #[test]
    fn parses_empty_rules_and_unknown_policy_defaults_to_reject() {
        let schema = parse_schema("fields = []\n").expect("valid empty schema");
        assert!(!schema.allow_unknown);
        assert!(schema.rules.is_empty());
    }

    #[test]
    fn parses_allow_policy_and_preserves_field_declaration_order() {
        let schema = parse_schema(
            r#"
unknown = "allow"

[[fields]]
path = "/z"
kind = "bool"

[[fields]]
path = "/a"
kind = "string"
"#,
        )
        .expect("valid schema");

        assert!(schema.allow_unknown);
        assert_eq!(schema.rules.len(), 2);
        assert_eq!(schema.rules[0].path, "/z");
        assert_eq!(schema.rules[0].kind, Kind::Bool);
        assert_eq!(schema.rules[1].path, "/a");
        assert_eq!(schema.rules[1].kind, Kind::String);
    }

    #[test]
    fn parses_defaults_and_required_independently() {
        let schema = parse_schema(
            r#"
fields = [
  { path = "/name", kind = "string", required = false, default = "guest" },
  { path = "/count", kind = "int", default = 0 },
  { path = "/enabled", kind = "bool", required = false },
]
"#,
        )
        .expect("valid schema");

        assert!(!schema.rules[0].required);
        assert_eq!(
            schema.rules[0].default,
            Some(toml::Value::String("guest".into()))
        );
        assert!(schema.rules[1].required);
        assert_eq!(schema.rules[1].default, Some(toml::Value::Integer(0)));
        assert!(!schema.rules[2].required);
        assert_eq!(schema.rules[2].default, None);
    }

    #[test]
    fn defaults_must_match_exact_scalar_kind() {
        assert_eq!(
            invalid_path("fields = [{ path = \"/n\", kind = \"int\", default = 1.0 }]\n"),
            "/fields/0/default"
        );
        assert_eq!(
            invalid_path("fields = [{ path = \"/n\", kind = \"bool\", default = 0 }]\n"),
            "/fields/0/default"
        );
    }

    #[test]
    fn kind_matching_is_exact() {
        assert!(Kind::String.matches(&toml::Value::String(String::new())));
        assert!(Kind::Int.matches(&toml::Value::Integer(0)));
        assert!(Kind::Bool.matches(&toml::Value::Boolean(false)));
        assert!(!Kind::Int.matches(&toml::Value::Float(1.0)));
        assert!(!Kind::Bool.matches(&toml::Value::Integer(1)));
    }

    #[test]
    fn decodes_rfc6901_segments_and_empty_keys() {
        let schema = parse_schema(r#"fields = [{ path = "/a~1b/~0name/", kind = "string" }]"#)
            .expect("valid pointer");
        assert_eq!(
            schema.rules[0].segments,
            vec!["a/b".to_owned(), "~name".to_owned(), String::new()]
        );
    }

    #[test]
    fn rejects_invalid_pointer_escapes_and_relative_paths() {
        assert_eq!(
            invalid_path("fields = [{ path = \"/bad~2key\", kind = \"int\" }]"),
            "/fields/0/path"
        );
        assert_eq!(
            invalid_path("fields = [{ path = \"relative\", kind = \"int\" }]"),
            "/fields/0/path"
        );
        assert_eq!(
            invalid_path("fields = [{ path = \"\", kind = \"int\" }]"),
            "/fields/0/path"
        );
    }

    #[test]
    fn rejects_duplicate_and_ancestor_paths_but_allows_siblings() {
        assert_eq!(
            invalid_path(
                "fields = [{ path = \"/a\", kind = \"int\" }, { path = \"/a\", kind = \"bool\" }]",
            ),
            "/fields/1/path"
        );
        assert_eq!(
            invalid_path(
                "fields = [{ path = \"/a/b\", kind = \"int\" }, { path = \"/a\", kind = \"bool\" }]",
            ),
            "/fields/0/path"
        );
        assert!(
            parse_schema(
                "fields = [{ path = \"/a\", kind = \"int\" }, { path = \"/ab\", kind = \"bool\" }]"
            )
            .is_ok()
        );
    }

    #[test]
    fn rejects_unknown_and_missing_schema_properties_at_schema_paths() {
        assert_eq!(invalid_path("fields = []\nextra = true\n"), "/extra");
        assert_eq!(
            invalid_path("fields = [{ path = \"/a\", kind = \"int\", extra = 1 }]"),
            "/fields/0/extra"
        );
        assert_eq!(invalid_path("unknown = 1\nfields = []"), "/unknown");
        assert_eq!(
            invalid_path("fields = [{ path = \"/a\" }]"),
            "/fields/0/kind"
        );
        assert_eq!(
            invalid_path("unknown = \"ignore\"\nfields = []"),
            "/unknown"
        );
        assert_eq!(invalid_path(""), "/fields");
    }

    #[test]
    fn syntax_errors_keep_the_parser_byte_offset() {
        let source = "fields = [\n";
        let expected = toml::Table::from_str(source)
            .expect_err("test input must be invalid TOML")
            .span()
            .map_or(0, |span| span.start.min(source.len()));
        assert!(matches!(
            parse_schema(source),
            Err(SchemaError::Syntax(offset)) if offset == expected
        ));
    }

    #[test]
    fn enforces_schema_size_rule_count_path_size_and_segment_limits() {
        let oversized = " ".repeat(MAX_SCHEMA_BYTES + 1);
        limit(&oversized);

        let mut too_many_rules = String::from("fields = [\n");
        for index in 0..1_025 {
            too_many_rules.push_str(&format!(
                "{{ path = \"/field-{index}\", kind = \"int\" }},\n"
            ));
        }
        too_many_rules.push_str("]\n");
        limit(&too_many_rules);

        let too_long_path = format!(
            "fields = [{{ path = \"/{}\", kind = \"int\" }}]",
            "a".repeat(MAX_PATH_BYTES)
        );
        limit(&too_long_path);

        let valid_depth = format!(
            "fields = [{{ path = \"/{}x\", kind = \"int\" }}]",
            "a/".repeat(31)
        );
        assert_eq!(
            parse_schema(&valid_depth)
                .expect("32 segments allowed")
                .rules[0]
                .segments
                .len(),
            32
        );

        let too_deep = format!(
            "fields = [{{ path = \"/{}x\", kind = \"int\" }}]",
            "a/".repeat(32)
        );
        limit(&too_deep);
    }

    #[test]
    fn bounds_unknown_property_error_paths() {
        let long_key = "x".repeat(MAX_PATH_BYTES + 1);
        let source = format!("fields = []\n\"{long_key}\" = true\n");
        assert_eq!(invalid_path(&source), "");
    }
}
