use std::fmt::Write as _;

use super::{Bridge, Compound, Enum, FieldType, Record, Scalar, exported};

impl FieldType {
    pub(super) fn needs_composite_codec(&self) -> bool {
        match self {
            Self::Compound(Compound::Array(_) | Compound::Map(_) | Compound::Record(_)) => true,
            Self::Compound(Compound::Option(item)) => item.needs_composite_codec(),
            _ => false,
        }
    }

    pub(super) fn is_option(&self) -> bool {
        matches!(self, Self::Compound(Compound::Option(_)))
    }

    pub(super) fn is_i64(&self) -> bool {
        match self {
            Self::Scalar(Scalar::I64) => true,
            Self::Compound(Compound::Option(item)) => item.is_i64(),
            _ => false,
        }
    }

    pub(super) fn needs_go_check(&self) -> bool {
        match self {
            Self::Scalar(ty) => *ty == Scalar::String,
            Self::Compound(Compound::Option(item)) => item.needs_go_check(),
            Self::Compound(_) => true,
        }
    }

    pub(super) fn uses_i32(&self) -> bool {
        match self {
            Self::Scalar(ty) => *ty == Scalar::I32,
            Self::Compound(
                Compound::Array(item) | Compound::Map(item) | Compound::Option(item),
            ) => item.uses_i32(),
            Self::Compound(Compound::Record(ty)) => {
                ty.fields.iter().any(|field| field.ty.uses_i32())
            }
            Self::Compound(Compound::Enum(ty)) => ty
                .variants
                .iter()
                .filter_map(|variant| variant.payload.as_ref())
                .any(Self::uses_i32),
        }
    }

    pub(super) fn scatto(&self) -> String {
        match self {
            Self::Scalar(ty) => ty.scatto().to_owned(),
            Self::Compound(Compound::Array(item)) => format!("Array<{}>", item.scatto()),
            Self::Compound(Compound::Map(item)) => format!("Map<String, {}>", item.scatto()),
            Self::Compound(Compound::Option(item)) => format!("Option<{}>", item.scatto()),
            Self::Compound(Compound::Record(record)) => record.name.clone(),
            Self::Compound(Compound::Enum(ty)) => ty.name.clone(),
        }
    }

    pub(super) fn go(&self) -> String {
        match self {
            Self::Scalar(ty) => ty.go().to_owned(),
            Self::Compound(Compound::Array(item)) => format!("[]{}", item.go()),
            Self::Compound(Compound::Map(item)) => format!("map[string]{}", item.go()),
            Self::Compound(Compound::Option(item)) => format!("*{}", item.go()),
            Self::Compound(Compound::Record(record)) => record.name.clone(),
            Self::Compound(Compound::Enum(ty)) => ty.name.clone(),
        }
    }

    fn go_codec(&self, encode: bool) -> String {
        let operation = if encode { "Encode" } else { "Decode" };
        match self {
            Self::Scalar(ty) => format!("bridge{operation}{}", ty.scatto()),
            Self::Compound(Compound::Record(record)) => {
                format!("bridge{operation}Record{}", record.name)
            }
            Self::Compound(Compound::Enum(ty)) => format!("bridge{operation}Enum{}", ty.name),
            Self::Compound(Compound::Array(item)) => {
                format!("bridge{operation}Array({})", item.go_codec(encode))
            }
            Self::Compound(Compound::Map(item)) => {
                format!("bridge{operation}Map({})", item.go_codec(encode))
            }
            Self::Compound(Compound::Option(item)) => {
                format!("bridge{operation}Option({})", item.go_codec(encode))
            }
        }
    }
}

pub(super) fn emit_go_codecs(out: &mut String, bridge: &Bridge) {
    out.push_str(include_str!("bridge_i32.go.in"));
    out.push_str(include_str!("bridge_compound.go.in"));
    for record in bridge.records() {
        let name = &record.name;
        let keys = record
            .fields
            .iter()
            .map(|field| format!("\"{}\"", field.name))
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(out, "\nfunc bridgeDecodeRecord{name}(raw json.RawMessage) ({name}, bool) {{\n\tvar result {name}\n\tfields, ok := bridgeFields(raw, {keys})\n\tif !ok {{\n\t\treturn result, false\n\t}}").unwrap();
        for field in &record.fields {
            let access = format!("result.{}", exported(&field.name));
            writeln!(
                out,
                "\tif {access}, ok = {}(fields[\"{}\"]); !ok {{\n\t\treturn result, false\n\t}}",
                field.ty.go_codec(false),
                field.name
            )
            .unwrap();
            if let Some(limit) = field.max_bytes {
                writeln!(
                    out,
                    "\tif {} {{\n\t\treturn result, false\n\t}}",
                    go_string_exceeds(&field.ty, &access, limit)
                )
                .unwrap();
            }
        }
        out.push_str("\treturn result, true\n}\n");
        writeln!(out, "\nfunc bridgeEncodeRecord{name}(value {name}, budget *int) (any, bool) {{\n\tif !bridgeSpend(budget, 2) {{\n\t\treturn nil, false\n\t}}\n\tresult := make(map[string]any, {})\n\tvar ok bool",record.fields.len()).unwrap();
        for field in &record.fields {
            let access = format!("value.{}", exported(&field.name));
            writeln!(
                out,
                "\tif !bridgeSpend(budget, {}) {{\n\t\treturn nil, false\n\t}}",
                field.name.len() + 3
            )
            .unwrap();
            if let Some(limit) = field.max_bytes {
                writeln!(
                    out,
                    "\tif {} {{\n\t\treturn nil, false\n\t}}",
                    go_string_exceeds(&field.ty, &access, limit)
                )
                .unwrap();
            }
            writeln!(out, "\tif result[\"{}\"], ok = {}({access}, budget); !ok {{\n\t\treturn nil, false\n\t}}",field.name,field.ty.go_codec(true)).unwrap();
        }
        out.push_str("\treturn result, true\n}\n");
    }
}

fn go_string_exceeds(ty: &FieldType, access: &str, limit: u32) -> String {
    if ty.is_option() {
        format!("{access} != nil && len(*{access}) > {limit}")
    } else {
        format!("len({access}) > {limit}")
    }
}

pub(super) fn emit_go_enum_codecs(out: &mut String, ty: &Enum) {
    let name = &ty.name;
    writeln!(
        out,
        r#"
func bridgeDecodeEnum{name}(raw json.RawMessage) ({name}, bool) {{
    fields, err := bridgeReadObject(raw, true, "tag", "value")
    if err != nil {{
        fields, err = bridgeObject(raw, "tag")
        if err != nil {{
            return {name}{{}}, false
        }}
    }}
    tag, ok := bridgeDecodeString(fields["tag"])
    if !ok {{
        return {name}{{}}, false
    }}
    payload, hasPayload := fields["value"]
    _ = payload
    switch tag {{"#
    )
    .unwrap();
    for variant in &ty.variants {
        let tag = &variant.name;
        writeln!(out, "\tcase \"{tag}\":").unwrap();
        if let Some(payload) = &variant.payload {
            let decode = payload.go_codec(false);
            writeln!(out, "\t\tif !hasPayload {{\n\t\t\treturn {name}{{}}, false\n\t\t}}\n\t\tvalue, valid := {decode}(payload)\n\t\treturn {name}{{}}.New{tag}(value), valid").unwrap();
        } else {
            writeln!(out, "\t\treturn {name}{{}}.New{tag}(), !hasPayload").unwrap();
        }
    }
    writeln!(out, "\t}}\n\treturn {name}{{}}, false\n}}").unwrap();
    writeln!(
        out,
        r#"
func bridgeEncodeEnum{name}(value {name}, budget *int) (any, bool) {{
    if !bridgeSpend(budget, len(value.tag)+10) {{
        return nil, false
    }}
    switch value.tag {{"#
    )
    .unwrap();
    for (index, variant) in ty.variants.iter().enumerate() {
        writeln!(out, "\tcase \"{}\":", variant.name).unwrap();
        if let Some(payload) = &variant.payload {
            let encode = payload.go_codec(true);
            writeln!(out, "\t\tif !bridgeSpend(budget, 9) {{\n\t\t\treturn nil, false\n\t\t}}\n\t\tpayload, valid := {encode}(value.value{index}, budget)\n\t\treturn map[string]any{{\"tag\": value.tag, \"value\": payload}}, valid").unwrap();
        } else {
            out.push_str("\t\treturn map[string]any{\"tag\": value.tag}, true\n");
        }
    }
    writeln!(out, r#"    }}
    return nil, false
}}

func (value {name}) MarshalJSON() ([]byte, error) {{
    budget := bridgeFrameLimit
    encoded, ok := bridgeEncodeEnum{name}(value, &budget)
    if !ok {{
        return nil, errBridge
    }}
    data, err := json.Marshal(encoded)
    if err != nil || len(data) > bridgeFrameLimit {{
        return nil, errBridge
    }}
    return data, nil
}}

func (value *{name}) UnmarshalJSON(data []byte) error {{
    if len(data) > bridgeFrameLimit || !utf8.Valid(data) || !json.Valid(data) || !bridgeValidEscapes(data) {{
        return errBridge
    }}
    decoded, ok := bridgeDecodeEnum{name}(data)
    if !ok {{
        return errBridge
    }}
    *value = decoded
    return nil
}}"#).unwrap();
}

impl FieldType {
    fn has_limits(&self) -> bool {
        match self {
            Self::Scalar(_) => false,
            Self::Compound(
                Compound::Array(item) | Compound::Map(item) | Compound::Option(item),
            ) => item.has_limits(),
            Self::Compound(Compound::Record(record)) => record.has_limits(),
            Self::Compound(Compound::Enum(ty)) => ty.has_limits(),
        }
    }
}

impl Record {
    pub(super) fn has_limits(&self) -> bool {
        self.fields
            .iter()
            .any(|field| field.max_bytes.is_some() || field.ty.has_limits())
    }
}

impl Enum {
    fn has_limits(&self) -> bool {
        self.variants
            .iter()
            .filter_map(|variant| variant.payload.as_ref())
            .any(FieldType::has_limits)
    }
}

pub(super) fn emit_scatto_limits(out: &mut String, bridge: &Bridge) {
    for record in bridge.records().filter(|record| record.has_limits()) {
        let name = &record.name;
        let mut helpers = String::new();
        writeln!(out, "\nfn bridge_fits_{name}(value: {name}) -> Bool {{").unwrap();
        for (index, field) in record.fields.iter().enumerate() {
            let predicate = if let Some(check) = field.scatto_limit("value") {
                check
            } else if field.ty.has_limits() {
                let helper =
                    emit_scatto_type_limit(&mut helpers, &field.ty, &format!("{name}_{index}"));
                format!("{helper}(value.{})", field.name)
            } else {
                continue;
            };
            writeln!(out, "    if !{predicate} {{\n        return false\n    }}").unwrap();
        }
        out.push_str("    return true\n}\n");
        out.push_str(&helpers);
    }
    for ty in bridge.enums().into_values().filter(|ty| ty.has_limits()) {
        let name = &ty.name;
        let mut helpers = String::new();
        writeln!(
            out,
            "\nfn bridge_fits_{name}(value: {name}) -> Bool {{\n    return match value {{"
        )
        .unwrap();
        for (index, variant) in ty.variants.iter().enumerate() {
            let tag = &variant.name;
            match &variant.payload {
                Some(payload) if payload.has_limits() => {
                    let helper =
                        emit_scatto_type_limit(&mut helpers, payload, &format!("{name}_{index}"));
                    writeln!(out, "        {name}.{tag}(item) => {helper}(item),").unwrap();
                }
                Some(_) => writeln!(out, "        {name}.{tag}(_) => true,").unwrap(),
                None => writeln!(out, "        {name}.{tag} => true,").unwrap(),
            }
        }
        out.push_str("    }\n}\n");
        out.push_str(&helpers);
    }
}

fn emit_scatto_type_limit(out: &mut String, ty: &FieldType, stem: &str) -> String {
    let FieldType::Compound(kind) = ty else {
        unreachable!("only record fields carry limits");
    };
    let (item, container) = match kind {
        Compound::Record(record) => return format!("bridge_fits_{}", record.name),
        Compound::Enum(ty) => return format!("bridge_fits_{}", ty.name),
        Compound::Array(item) => (item, "array"),
        Compound::Map(item) => (item, "map"),
        Compound::Option(item) => (item, "option"),
    };
    let check = emit_scatto_type_limit(out, item, &format!("{stem}_item"));
    let name = format!("bridge_check_field_{stem}");
    writeln!(out, "\nfn {name}(values: {}) -> Bool {{", ty.scatto()).unwrap();
    if container == "option" {
        writeln!(out, "    return match values {{\n        Some(item) => {check}(item),\n        None => true,\n    }}").unwrap();
    } else {
        let value = if container == "map" { "item.1" } else { "item" };
        writeln!(out, "    for item in values {{\n        if !{check}({value}) {{\n            return false\n        }}\n    }}\n    return true").unwrap();
    }
    out.push_str("}\n");
    name
}
