use std::fmt::Write as _;

use super::{Bridge, Compound, FieldType, Record, exported};

impl FieldType {
    pub(super) fn nested_record(&self) -> Option<&Record> {
        match self {
            Self::Scalar(_) => None,
            Self::Compound(
                Compound::Array(item) | Compound::Map(item) | Compound::Option(item),
            ) => item.nested_record(),
            Self::Compound(Compound::Record(record)) => Some(record),
        }
    }

    pub(super) fn scatto(&self) -> String {
        match self {
            Self::Scalar(ty) => ty.scatto().to_owned(),
            Self::Compound(Compound::Array(item)) => format!("Array<{}>", item.scatto()),
            Self::Compound(Compound::Map(item)) => format!("Map<String, {}>", item.scatto()),
            Self::Compound(Compound::Option(item)) => format!("Option<{}>", item.scatto()),
            Self::Compound(Compound::Record(record)) => record.name.clone(),
        }
    }

    pub(super) fn go(&self) -> String {
        match self {
            Self::Scalar(ty) => ty.go().to_owned(),
            Self::Compound(Compound::Array(item)) => format!("[]{}", item.go()),
            Self::Compound(Compound::Map(item)) => format!("map[string]{}", item.go()),
            Self::Compound(Compound::Option(item)) => format!("*{}", item.go()),
            Self::Compound(Compound::Record(record)) => record.name.clone(),
        }
    }

    fn go_codec(&self, encode: bool) -> String {
        let operation = if encode { "Encode" } else { "Decode" };
        match self {
            Self::Scalar(ty) => format!("bridge{operation}{}", ty.scatto()),
            Self::Compound(Compound::Record(record)) => {
                format!("bridge{operation}Record{}", record.name)
            }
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
                    "\tif len({access}) > {limit} {{\n\t\treturn result, false\n\t}}"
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
                    "\tif len({access}) > {limit} {{\n\t\treturn nil, false\n\t}}"
                )
                .unwrap();
            }
            writeln!(out, "\tif result[\"{}\"], ok = {}({access}, budget); !ok {{\n\t\treturn nil, false\n\t}}",field.name,field.ty.go_codec(true)).unwrap();
        }
        out.push_str("\treturn result, true\n}\n");
    }
}

impl FieldType {
    fn has_limits(&self) -> bool {
        match self {
            Self::Scalar(_) => false,
            Self::Compound(
                Compound::Array(item) | Compound::Map(item) | Compound::Option(item),
            ) => item.has_limits(),
            Self::Compound(Compound::Record(record)) => record.has_limits(),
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

pub(super) fn emit_scatto_limits(out: &mut String, bridge: &Bridge) {
    for record in bridge.records().filter(|record| record.has_limits()) {
        let name = &record.name;
        let mut helpers = String::new();
        writeln!(out, "\nfn bridge_fits_{name}(value: {name}) -> Bool {{").unwrap();
        for (index, field) in record.fields.iter().enumerate() {
            let value = format!("value.{}", field.name);
            let predicate = if let Some(limit) = field.max_bytes {
                format!("fits_bytes({value}, {limit})")
            } else if field.ty.has_limits() {
                let helper =
                    emit_scatto_type_limit(&mut helpers, &field.ty, &format!("{name}_{index}"));
                format!("{helper}({value})")
            } else {
                continue;
            };
            writeln!(out, "    if !{predicate} {{\n        return false\n    }}").unwrap();
        }
        out.push_str("    return true\n}\n");
        out.push_str(&helpers);
    }
}

fn emit_scatto_type_limit(out: &mut String, ty: &FieldType, stem: &str) -> String {
    let FieldType::Compound(kind) = ty else {
        unreachable!("only record fields carry limits");
    };
    let (item, container) = match kind {
        Compound::Record(record) => return format!("bridge_fits_{}", record.name),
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
