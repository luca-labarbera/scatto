use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::model::{Base, Location, Operation, Security, Service, Shape, Wire};
use crate::validation::{Segment, parse_path};

const I64_PATTERN: &str = "^(?:0|-?[1-9][0-9]{0,18})(?![\\s\\S])";

pub(crate) fn document(service: &Service) -> Value {
    let mut schemas = Map::new();
    for named in &service.types {
        let schema = match &named.shape {
            Shape::Record { fields } => record(
                fields
                    .iter()
                    .map(|field| (field.name.as_str(), wire(&field.ty))),
            ),
            Shape::Enum { variants } => {
                let cases: Vec<_> = variants
                    .iter()
                    .map(|variant| {
                        let mut fields =
                            vec![("tag", json!({"const": variant.tag, "type": "string"}))];
                        if let Some(value) = &variant.value {
                            fields.push(("value", wire(value)));
                        }
                        let mut schema = record(fields);
                        if variant.value.is_none() {
                            schema["not"] = json!({"required": ["value"]});
                        }
                        schema
                    })
                    .collect();
                json!({"oneOf": cases})
            }
            Shape::Scalar { base, constraints } => {
                let mut schema = match base {
                    Base::String => wire(&Wire::String),
                    Base::I32 => wire(&Wire::I32),
                    Base::I64 => wire(&Wire::I64),
                };
                if let Some(min) = constraints.min_utf8_bytes {
                    schema["x-scatto-min-utf8-bytes"] = json!(min);
                }
                if let Some(max) = constraints.max_utf8_bytes {
                    schema["x-scatto-max-utf8-bytes"] = json!(max);
                }
                for (standard, extension, bound) in [
                    ("minimum", "x-scatto-min-integer", &constraints.min_int),
                    ("maximum", "x-scatto-max-integer", &constraints.max_int),
                ] {
                    if let Some(bound) = bound {
                        if *base == Base::I32 {
                            schema[standard] =
                                json!(bound.parse::<i32>().expect("validated i32 bound"));
                        } else {
                            schema[extension] = json!(bound);
                        }
                    }
                }
                schema
            }
        };
        schemas.insert(named.name.clone(), schema);
    }

    // OpenAPI identifies paths independently of HTTP method. Use one path item
    // for equivalent templates, taking placeholder names from its first operation.
    let mut paths = Map::new();
    let mut templates = BTreeMap::new();
    for op in &service.operations {
        let segments = parse_path(&op.path).expect("validated route");
        let key: Vec<_> = segments
            .iter()
            .map(|segment| match segment {
                Segment::Literal(value) => Some(*value),
                Segment::Parameter(_) => None,
            })
            .collect();
        let (path, names) = templates.entry(key).or_insert_with(|| {
            let names: Vec<_> = segments
                .iter()
                .filter_map(|segment| match segment {
                    Segment::Parameter(name) => Some(*name),
                    Segment::Literal(_) => None,
                })
                .collect();
            (op.path.clone(), names)
        });
        let aliases = segments
            .iter()
            .filter_map(|segment| match segment {
                Segment::Parameter(name) => Some(*name),
                Segment::Literal(_) => None,
            })
            .zip(names.iter().copied())
            .collect();
        let item = paths.entry(path.clone()).or_insert_with(|| json!({}));
        item[op.method.openapi_key()] = operation(op, &aliases);
    }

    let mut components = json!({"schemas": schemas});
    if service
        .operations
        .iter()
        .any(|op| matches!(op.security, Security::Bearer))
    {
        components["securitySchemes"] = json!({"bearerAuth": {"type": "http", "scheme": "bearer"}});
    }
    json!({
        "openapi": "3.1.0",
        "info": {"title": service.service, "version": service.version},
        "paths": paths,
        "components": components,
        "x-scatto-contract-origin": "contract-file",
    })
}

fn operation(op: &Operation, aliases: &BTreeMap<&str, &str>) -> Value {
    let parameters: Vec<_> = op.parameters.iter().map(|param| {
        let location = if param.location == Location::Path { "path" } else { "query" };
        let name = if param.location == Location::Path {
            aliases[param.name.as_str()]
        } else {
            &param.name
        };
        let mut output = json!({"in": location, "name": name, "required": param.required, "schema": wire(&param.ty)});
        if name != param.name {
            output["x-scatto-parameter-name"] = json!(param.name);
        }
        output
    }).collect();
    let responses: Map<_, _> = op
        .responses
        .iter()
        .map(|response| {
            let mut output = json!({"description": format!("HTTP {}", response.status)});
            if let Some(ty) = &response.body {
                output["content"] = json!({"application/json": {"schema": wire(ty)}});
            }
            (response.status.to_string(), output)
        })
        .collect();
    let security = match op.security {
        Security::Public => json!([]),
        Security::Bearer => json!([{"bearerAuth": []}]),
    };
    let mut result = json!({"operationId": op.id, "parameters": parameters, "responses": responses, "security": security});
    if let Some(body) = &op.body {
        result["requestBody"] =
            json!({"required": true, "content": {"application/json": {"schema": wire(body)}}});
    }
    result
}

fn record<'a>(fields: impl IntoIterator<Item = (&'a str, Value)>) -> Value {
    let properties: Map<_, _> = fields
        .into_iter()
        .map(|(name, schema)| (name.to_owned(), schema))
        .collect();
    let required: Vec<_> = properties.keys().collect();
    json!({
        "type": "object", "properties": properties, "required": required,
        "x-scatto-request-exact-fields": true,
    })
}

fn wire(ty: &Wire) -> Value {
    match ty {
        Wire::Bool => json!({"type": "boolean"}),
        Wire::String => json!({"type": "string"}),
        Wire::I32 => {
            json!({"type": "integer", "format": "int32", "minimum": i32::MIN, "maximum": i32::MAX})
        }
        Wire::I64 => json!({
            "type": "string", "pattern": I64_PATTERN,
            "description": "Canonical decimal string in the signed 64-bit range",
            "x-scatto-min-integer": i64::MIN.to_string(),
            "x-scatto-max-integer": i64::MAX.to_string(),
        }),
        Wire::F64 => json!({"type": "number", "format": "double"}),
        Wire::Bytes => json!({"type": "string", "contentEncoding": "base64"}),
        Wire::Ref { name } => json!({"$ref": format!("#/components/schemas/{name}")}),
        Wire::Array { item } => json!({"type": "array", "items": wire(item)}),
        Wire::Map { item } => json!({"type": "object", "additionalProperties": wire(item)}),
        Wire::Option { item } => json!({"anyOf": [wire(item), {"type": "null"}]}),
    }
}
