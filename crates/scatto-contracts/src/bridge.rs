//! Versioned, language-neutral IDL for the X3.12 stdio protocol.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::sync::OnceLock;

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::{Diagnostic, MAX_DOCUMENT_BYTES, json};

#[path = "bridge_compound.rs"]
mod compound;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Interface {
    schema_version: u32,
    service: String,
    methods: Vec<Method>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Method {
    name: String,
    params: Shape,
    result: Shape,
    #[serde(default)]
    errors: Vec<String>,
    #[serde(default)]
    idempotent: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Shape {
    record: Record,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Record {
    name: String,
    fields: Vec<Field>,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Field {
    name: String,
    #[serde(rename = "type")]
    ty: FieldType,
    max_bytes: Option<u32>,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(untagged)]
enum FieldType {
    Scalar(Scalar),
    Compound(Compound),
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Compound {
    Array(Box<FieldType>),
    Map(Box<FieldType>),
    Option(Box<FieldType>),
    Record(Record),
    Enum(Enum),
}

#[derive(Deserialize, PartialEq, Eq)]
struct Enum {
    name: String,
    variants: Vec<Variant>,
}

#[derive(Deserialize, PartialEq, Eq)]
struct Variant {
    name: String,
    payload: Option<FieldType>,
}

#[derive(PartialEq, Eq)]
enum Declaration<'a> {
    Record(&'a Record),
    Enum(&'a Enum),
}

fn register_type<'a>(
    names: &mut BTreeMap<&'a str, Declaration<'a>>,
    name: &'a str,
    declaration: Declaration<'a>,
    path: &str,
    code: &'static str,
) -> Result<(), Diagnostic> {
    if matches!(
        name,
        "BridgeHandler" | "ServeBridge" | "BridgeError" | "BridgeDigest"
    ) || names
        .get(name)
        .is_some_and(|existing| existing != &declaration)
    {
        return Err(Diagnostic::new(
            format!("{path}/name"),
            code,
            "choose a type name with one consistent definition outside the generated binding API",
        ));
    }
    names.insert(name, declaration);
    Ok(())
}

#[derive(Deserialize, PartialEq, Eq, Clone, Copy)]
enum Scalar {
    I32,
    I64,
    Bool,
    String,
}

impl Scalar {
    fn scatto(self) -> &'static str {
        match self {
            Self::I32 => "I32",
            Self::I64 => "I64",
            Self::Bool => "Bool",
            Self::String => "String",
        }
    }

    fn go(self) -> &'static str {
        match self {
            Self::I32 => "int32",
            Self::I64 => "int64",
            Self::Bool => "bool",
            Self::String => "string",
        }
    }
}

pub struct Bridge {
    interface: Interface,
    digest: String,
}

fn exported(name: &str) -> String {
    let mut name = name.to_owned();
    name[..1].make_ascii_uppercase();
    name
}

pub fn parse(input: &[u8]) -> Result<Bridge, Diagnostic> {
    if input.len() > MAX_DOCUMENT_BYTES {
        return Err(Diagnostic::new("", "bridge.limit", "IDL exceeds 1 MiB"));
    }
    let value = json::parse(input)?;
    static VALIDATOR: OnceLock<jsonschema::Validator> = OnceLock::new();
    let validator = VALIDATOR.get_or_init(|| {
        let schema = serde_json::from_str(include_str!(
            "../../../schemas/extensions/bridge-idl.schema.json"
        ))
        .expect("embedded bridge schema");
        jsonschema::validator_for(&schema).expect("bridge schema compiles offline")
    });
    if let Err(error) = validator.validate(&value) {
        return Err(Diagnostic::new(
            error.instance_path().to_string(),
            "bridge.schema",
            format!("IDL violates schema keyword {}", error.kind().keyword()),
        ));
    }
    let interface: Interface = serde_json::from_value(value)
        .map_err(|error| Diagnostic::new("", "bridge.schema", error.to_string()))?;
    let mut names = BTreeSet::new();
    for (index, method) in interface.methods.iter().enumerate() {
        let path = format!("/methods/{index}");
        if !names.insert(&method.name) {
            return Err(Diagnostic::new(
                format!("{path}/name"),
                "bridge.method",
                "expected a unique lowercase method identifier",
            ));
        }
    }
    check_records(&interface, &[])?;
    Ok(Bridge {
        interface,
        digest: format!("{:x}", Sha256::digest(input)),
    })
}

fn check_records(interface: &Interface, reserved: &[&str]) -> Result<(), Diagnostic> {
    let mut records = BTreeMap::new();
    for (index, method) in interface.methods.iter().enumerate() {
        for (role, record) in [
            ("params", &method.params.record),
            ("result", &method.result.record),
        ] {
            validate_record(
                record,
                &format!("/methods/{index}/{role}/record"),
                &mut records,
                reserved,
            )?;
        }
    }
    Ok(())
}

fn validate_record<'a>(
    record: &'a Record,
    path: &str,
    records: &mut BTreeMap<&'a str, Declaration<'a>>,
    reserved: &[&str],
) -> Result<(), Diagnostic> {
    if reserved.contains(&record.name.as_str()) {
        return Err(Diagnostic::new(
            format!("{path}/name"),
            "bridge.record",
            "choose a record name outside the generated binding API",
        ));
    }
    register_type(
        records,
        &record.name,
        Declaration::Record(record),
        path,
        "bridge.record",
    )?;
    let mut fields = BTreeSet::new();
    for (index, field) in record.fields.iter().enumerate() {
        let path = format!("{path}/fields/{index}");
        if !fields.insert(&field.name) {
            return Err(Diagnostic::new(
                format!("{path}/name"),
                "bridge.field",
                "expected a unique lowercase field identifier",
            ));
        }
        validate_type(&field.ty, &format!("{path}/type"), records, reserved)?;
    }
    Ok(())
}

fn validate_type<'a>(
    ty: &'a FieldType,
    path: &str,
    records: &mut BTreeMap<&'a str, Declaration<'a>>,
    reserved: &[&str],
) -> Result<(), Diagnostic> {
    match ty {
        FieldType::Scalar(_) => Ok(()),
        FieldType::Compound(Compound::Array(item)) => {
            validate_type(item, &format!("{path}/array"), records, reserved)
        }
        FieldType::Compound(Compound::Map(item)) => {
            validate_type(item, &format!("{path}/map"), records, reserved)
        }
        FieldType::Compound(Compound::Option(item)) => {
            if matches!(item.as_ref(), FieldType::Compound(Compound::Option(_))) {
                return Err(Diagnostic::new(
                    format!("{path}/option"),
                    "bridge.option",
                    "an Option directly inside another Option has an ambiguous null representation",
                ));
            }
            validate_type(item, &format!("{path}/option"), records, reserved)
        }
        FieldType::Compound(Compound::Record(record)) => {
            validate_record(record, &format!("{path}/record"), records, reserved)
        }
        FieldType::Compound(Compound::Enum(ty)) => {
            let path = format!("{path}/enum");
            if matches!(
                ty.name.as_str(),
                "BridgeOutcome"
                    | "BridgeClient"
                    | "NewBridgeClient"
                    | "ErrBridgeDenied"
                    | "ErrBridgeRequest"
                    | "ErrBridgeLimit"
                    | "ErrBridgeProtocol"
            ) {
                return Err(Diagnostic::new(
                    format!("{path}/name"),
                    "bridge.enum",
                    "choose a type name outside the generated binding API",
                ));
            }
            register_type(
                records,
                &ty.name,
                Declaration::Enum(ty),
                &path,
                "bridge.enum",
            )?;
            let mut variants = BTreeSet::new();
            for (i, variant) in ty.variants.iter().enumerate() {
                let path = format!("{path}/variants/{i}");
                if !variants.insert(&variant.name) {
                    return Err(Diagnostic::new(
                        format!("{path}/name"),
                        "bridge.variant",
                        "expected a unique enum variant name",
                    ));
                }
                if let Some(payload) = &variant.payload {
                    validate_type(payload, &format!("{path}/payload"), records, reserved)?;
                }
            }
            Ok(())
        }
    }
}

const FITS_BYTES: &str = r#"// An offset inside a UTF-8 scalar is still inside the string.
fn fits_bytes(value: String, limit: Int) -> Bool {
    let after = limit + 1
    return match text.slice_bytes(value, after, after) {
        Err(TextError.OutOfRange) => true,
        _ => false,
    }
}
"#;

const FITS_OPTIONAL_BYTES: &str = r#"
fn fits_optional_bytes(value: Option<String>, limit: Int) -> Bool {
    return match value {
        Some(text) => fits_bytes(text, limit),
        None => true,
    }
}
"#;

impl Field {
    fn scatto_limit(&self, value: &str) -> Option<String> {
        let limit = self.max_bytes?;
        let check = if self.ty.is_option() {
            "fits_optional_bytes"
        } else {
            "fits_bytes"
        };
        Some(format!("{check}({value}.{}, {limit})", self.name))
    }
}

impl Bridge {
    pub fn digest(&self) -> &str {
        &self.digest
    }

    pub fn plan(&self) -> serde_json::Value {
        let methods: Vec<_> = self.interface.methods.iter().map(|method| serde_json::json!({
            "name": method.name, "params": method.params.record.name, "result": method.result.record.name,
            "errors": method.errors, "idempotent": method.idempotent
        })).collect();
        serde_json::json!({
            "schema_version": self.interface.schema_version, "service": self.interface.service,
            "idl_sha256": self.digest, "methods": methods
        })
    }

    fn declarations(&self) -> impl Iterator<Item = Declaration<'_>> {
        fn record<'a>(
            record: &'a Record,
            names: &mut BTreeSet<&'a str>,
            declarations: &mut Vec<Declaration<'a>>,
        ) {
            if names.insert(&record.name) {
                declarations.push(Declaration::Record(record));
                for field in &record.fields {
                    visit(&field.ty, names, declarations);
                }
            }
        }

        fn visit<'a>(
            ty: &'a FieldType,
            names: &mut BTreeSet<&'a str>,
            declarations: &mut Vec<Declaration<'a>>,
        ) {
            match ty {
                FieldType::Scalar(_) => (),
                FieldType::Compound(
                    Compound::Array(item) | Compound::Map(item) | Compound::Option(item),
                ) => {
                    visit(item, names, declarations);
                }
                FieldType::Compound(Compound::Record(ty)) => record(ty, names, declarations),
                FieldType::Compound(Compound::Enum(ty)) => {
                    if names.insert(&ty.name) {
                        declarations.push(Declaration::Enum(ty));
                        for payload in ty
                            .variants
                            .iter()
                            .filter_map(|variant| variant.payload.as_ref())
                        {
                            visit(payload, names, declarations);
                        }
                    }
                }
            }
        }

        let mut names = BTreeSet::new();
        let mut declarations = Vec::new();
        for method in &self.interface.methods {
            record(&method.params.record, &mut names, &mut declarations);
            record(&method.result.record, &mut names, &mut declarations);
        }
        declarations.into_iter()
    }

    fn records(&self) -> impl Iterator<Item = &Record> {
        self.declarations()
            .filter_map(|declaration| match declaration {
                Declaration::Record(ty) => Some(ty),
                Declaration::Enum(_) => None,
            })
    }

    fn enums(&self) -> BTreeMap<&str, &Enum> {
        self.declarations()
            .filter_map(|declaration| match declaration {
                Declaration::Record(_) => None,
                Declaration::Enum(ty) => Some((ty.name.as_str(), ty)),
            })
            .collect()
    }

    fn needs_composite_codecs(&self) -> bool {
        self.declarations().any(|declaration| match declaration {
            Declaration::Record(ty) => ty
                .fields
                .iter()
                .any(|field| field.ty.needs_composite_codec()),
            Declaration::Enum(ty) => ty
                .variants
                .iter()
                .filter_map(|variant| variant.payload.as_ref())
                .any(FieldType::needs_composite_codec),
        })
    }

    fn emit_optional_byte_check(&self, out: &mut String) {
        if self
            .records()
            .flat_map(|record| &record.fields)
            .any(|field| field.max_bytes.is_some() && field.ty.is_option())
        {
            out.push_str(FITS_OPTIONAL_BYTES);
        }
    }

    fn emit_scatto_records(&self, out: &mut String) {
        for ty in self.enums().into_values() {
            writeln!(out, "\npub enum {} {{", ty.name).unwrap();
            for variant in &ty.variants {
                let name = &variant.name;
                match &variant.payload {
                    Some(payload) => writeln!(out, "    {name}({}),", payload.scatto()).unwrap(),
                    None => writeln!(out, "    {name},").unwrap(),
                }
            }
            out.push_str("}\n");
        }
        for record in self.records() {
            writeln!(out, "\npub struct {} {{", record.name).unwrap();
            for field in &record.fields {
                writeln!(out, "    pub {}: {},", field.name, field.ty.scatto()).unwrap();
            }
            out.push_str("}\n");
        }
    }

    pub fn scatto_client(&self) -> String {
        let mut out = format!(
            "// Generated by scatto bind bridge. IDL SHA-256 {}\nimport std.process\nimport std.json\n",
            self.digest
        );
        if self
            .records()
            .any(|r| r.fields.iter().any(|f| f.max_bytes.is_some()))
        {
            out.push_str("import std.text\n\n");
            out.push_str(FITS_BYTES);
        }
        self.emit_optional_byte_check(&mut out);
        self.emit_scatto_records(&mut out);
        let compounds = self.needs_composite_codecs();
        if compounds {
            compound::emit_scatto_limits(&mut out, self);
        }
        for method in &self.interface.methods {
            let name = &method.name;
            let params = &method.params.record;
            let result = &method.result.record;
            writeln!(out, "\npub async fn call_{name}(worker: String, request: {}, timeout_ms: Int) -> Result<{}, (ProcessError, Int, String)> effects [Process, Task] {{", params.name, result.name).unwrap();
            emit_limits(&mut out, params, "request", "InvalidRequest", compounds);
            writeln!(
                out,
                r#"    let encoded = json.encode_service(request)
    let body = match encoded {{
        Ok(data) => data,
        Err(_) => "",
    }}
    if body == "" {{
        return Err((ProcessError.InvalidRequest, 0, ""))
    }}
    let reply = await process.call(worker, "{}", "{name}", body, timeout_ms)
    let response = reply?
    let decoded = json.decode_service_response<{}>(response)"#,
                self.digest, result.name
            )
            .unwrap();
            let bounded = result.has_limits();
            out.push_str("    return match decoded {\n        Ok(value) => ");
            if !bounded {
                out.push_str("Ok(value),\n");
            } else {
                writeln!(out, "validate_{name}_value(value),").unwrap();
            }
            out.push_str("        Err(_) => Err((ProcessError.Protocol, 0, \"\")),\n    }\n}\n");
            if bounded {
                writeln!(out,"\nfn validate_{name}_value(value: {}) -> Result<{}, (ProcessError, Int, String)> {{",result.name,result.name).unwrap();
                emit_limits(&mut out, result, "value", "Protocol", compounds);
                out.push_str("    return Ok(value)\n}\n");
            }
        }
        out
    }
}

fn emit_limits(out: &mut String, record: &Record, value: &str, error: &str, compounds: bool) {
    if compounds {
        if record.has_limits() {
            writeln!(out, "    if !bridge_fits_{}({value}) {{\n        return Err((ProcessError.{error}, 0, \"\"))\n    }}", record.name).unwrap();
        }
        return;
    }
    for field in &record.fields {
        if let Some(check) = field.scatto_limit(value) {
            writeln!(
                out,
                "    if !{check} {{\n        return Err((ProcessError.{error}, 0, \"\"))\n    }}"
            )
            .unwrap();
        }
    }
}

impl Bridge {
    fn emit_go_records(&self, out: &mut String, compounds: bool) {
        for ty in self.enums().into_values() {
            emit_go_enum(out, ty, compounds);
        }
        for record in self.records() {
            writeln!(out, "type {} struct {{", record.name).unwrap();
            for field in &record.fields {
                let suffix = if field.ty.is_i64() { ",string" } else { "" };
                writeln!(
                    out,
                    "\t{} {} `json:\"{}{suffix}\"`",
                    exported(&field.name),
                    field.ty.go(),
                    field.name
                )
                .unwrap();
            }
            out.push_str("}\n\n");
        }
    }

    pub fn go_worker(&self) -> String {
        let mut out = go_source(include_str!("bridge_worker.go.in"));
        let compounds = self.needs_composite_codecs();
        if compounds {
            compound::emit_go_codecs(&mut out, self);
        } else {
            emit_i32_decoder(
                &mut out,
                self.interface
                    .methods
                    .iter()
                    .map(|method| &method.params.record)
                    .chain(self.records().filter(|record| {
                        record.fields.iter().any(|field| {
                            field.ty.is_option()
                                || matches!(field.ty, FieldType::Compound(Compound::Enum(_)))
                        })
                    })),
            );
        }
        writeln!(out, "\nconst BridgeDigest = \"{}\"\n", self.digest).unwrap();
        self.emit_go_records(&mut out, compounds);
        out.push_str("type BridgeHandler interface {\n");
        for method in &self.interface.methods {
            writeln!(
                out,
                "\t{}(context.Context, {}) ({}, *BridgeError)",
                exported(&method.name),
                method.params.record.name,
                method.result.record.name
            )
            .unwrap();
        }
        out.push_str("}\n\nfunc bridgeSupports(method string) bool {\n\tswitch method {\n");
        for method in &self.interface.methods {
            writeln!(out, "\tcase \"{}\":\n\t\treturn true", method.name).unwrap();
        }
        out.push_str("\t}\n\treturn false\n}\n\nfunc bridgeDispatch(ctx context.Context, handler BridgeHandler, method string, params json.RawMessage) (any, *BridgeError, error) {\n\tswitch method {\n");
        for method in &self.interface.methods {
            writeln!(out, "\tcase \"{}\":", method.name).unwrap();
            let request = &method.params.record;
            if compounds {
                writeln!(out, "\t\trequest, valid := bridgeDecodeRecord{}(params)\n\t\tif !valid {{\n\t\t\treturn nil, nil, errBridge\n\t\t}}", request.name).unwrap();
            } else {
                emit_go_decode(&mut out, request, "request", "params", "\t\t", "nil, nil");
                emit_go_bounds(&mut out, request, "request", "\t\t", "nil, nil, errBridge");
            }
            writeln!(
                out,
                "\t\treply, remote := handler.{}(ctx, request)",
                exported(&method.name)
            )
            .unwrap();
            out.push_str("\t\tif remote != nil {\n");
            emit_go_error_codes(&mut out, method, "\t\t\t", "nil, nil, errBridge");
            out.push_str("\t\t\treturn nil, remote, nil\n\t\t}\n");
            if compounds {
                writeln!(out, "\t\tbudget := bridgeFrameLimit\n\t\tencoded, valid := bridgeEncodeRecord{}(reply, &budget)\n\t\tif !valid {{\n\t\t\treturn nil, nil, errBridge\n\t\t}}\n\t\treturn encoded, nil, nil", method.result.record.name).unwrap();
            } else {
                emit_go_bounds(
                    &mut out,
                    &method.result.record,
                    "reply",
                    "\t\t",
                    "nil, nil, errBridge",
                );
                out.push_str("\t\treturn reply, nil, nil\n");
            }
        }
        out.push_str("\t}\n\treturn nil, nil, errBridge\n}\n");
        out
    }
}

fn emit_go_bounds(out: &mut String, record: &Record, value: &str, indent: &str, failure: &str) {
    if !record.fields.iter().any(|field| field.ty.needs_go_check()) {
        return;
    }
    let budget = format!("{value}Budget");
    writeln!(out, "{indent}{budget} := bridgeFrameLimit").unwrap();
    for field in &record.fields {
        let access = format!("{value}.{}", exported(&field.name));
        emit_go_check(
            out,
            &field.ty,
            &access,
            field.max_bytes,
            &budget,
            indent,
            failure,
        );
    }
}

fn emit_go_check(
    out: &mut String,
    ty: &FieldType,
    access: &str,
    limit: Option<u32>,
    budget: &str,
    indent: &str,
    failure: &str,
) {
    match ty {
        FieldType::Scalar(Scalar::String) => {
            let extra = limit
                .map(|n| format!(" || len({access}) > {n}"))
                .unwrap_or_default();
            writeln!(out, "{indent}if len({access}) > {budget}{extra} || !utf8.ValidString({access}) {{\n{indent}\treturn {failure}\n{indent}}}\n{indent}{budget} -= len({access})").unwrap();
        }
        FieldType::Compound(Compound::Option(inner)) if inner.needs_go_check() => {
            writeln!(out, "{indent}if {access} != nil {{").unwrap();
            emit_go_check(
                out,
                inner,
                &format!("(*{access})"),
                limit,
                budget,
                &format!("{indent}\t"),
                failure,
            );
            writeln!(out, "{indent}}}").unwrap();
        }
        FieldType::Compound(Compound::Enum(_)) => {
            writeln!(out, "{indent}if !{access}.bridgeCheck(&({budget})) {{\n{indent}\treturn {failure}\n{indent}}}").unwrap();
        }
        _ => (),
    }
}

fn go_source(template: &str) -> String {
    template
        .replace("{{BRIDGE_ESCAPES}}", include_str!("bridge_escapes.go.in"))
        .replace("{{BRIDGE_OBJECT}}", include_str!("bridge_wire.go.in"))
}

fn emit_i32_decoder<'a>(out: &mut String, mut decoded: impl Iterator<Item = &'a Record>) {
    if decoded.any(|record| record.fields.iter().any(|field| field.ty.uses_i32())) {
        out.push_str(include_str!("bridge_i32.go.in"));
    }
}

fn emit_go_decode(
    out: &mut String,
    record: &Record,
    target: &str,
    raw: &str,
    indent: &str,
    failure: &str,
) {
    let fields: Vec<_> = record
        .fields
        .iter()
        .map(|field| format!("\"{}\"", field.name))
        .collect();
    let nullable = record.fields.iter().any(|field| field.ty.is_option());
    let (object, extra) = if nullable {
        ("bridgeReadObject", ", true")
    } else {
        ("bridgeObject", "")
    };
    writeln!(out, "{indent}fields, err := {object}({raw}{extra}, {})\n{indent}if err != nil {{\n{indent}\treturn {failure}, err\n{indent}}}\n{indent}var {target} {}", fields.join(", "), record.name).unwrap();
    let failure = format!("{failure}, errBridge");
    for field in &record.fields {
        let raw = format!("fields[\"{}\"]", field.name);
        let access = format!("{target}.{}", exported(&field.name));
        emit_go_value(out, &field.ty, &raw, &access, indent, &failure, nullable);
    }
}

fn emit_go_value(
    out: &mut String,
    ty: &FieldType,
    raw: &str,
    access: &str,
    indent: &str,
    failure: &str,
    nullable: bool,
) {
    if let FieldType::Compound(Compound::Option(inner)) = ty {
        writeln!(
            out,
            "{indent}if !bytes.Equal({raw}, []byte(\"null\")) {{\n{indent}\tvar item {}",
            inner.go()
        )
        .unwrap();
        emit_go_value(
            out,
            inner,
            raw,
            "item",
            &format!("{indent}\t"),
            failure,
            false,
        );
        writeln!(out, "{indent}\t{access} = &item\n{indent}}}").unwrap();
        return;
    }
    let invalid = match ty {
        FieldType::Scalar(Scalar::I32) => format!("!bridgeInt32({raw}, &{access})"),
        FieldType::Scalar(Scalar::I64) => format!("!bridgeInt64({raw}, &{access})"),
        _ => {
            let null_check = if nullable {
                format!("bytes.Equal({raw}, []byte(\"null\")) || ")
            } else {
                String::new()
            };
            format!("{null_check}json.Unmarshal({raw}, &{access}) != nil")
        }
    };
    writeln!(
        out,
        "{indent}if {invalid} {{\n{indent}\treturn {failure}\n{indent}}}"
    )
    .unwrap();
}

fn emit_go_enum(out: &mut String, ty: &Enum, compounds: bool) {
    let name = &ty.name;
    writeln!(out, "\ntype {name} struct {{\n\ttag string").unwrap();
    for (index, variant) in ty.variants.iter().enumerate() {
        if let Some(payload) = &variant.payload {
            writeln!(out, "\tvalue{index} {}", payload.go()).unwrap();
        }
    }
    writeln!(
        out,
        "}}\n\nfunc (value {name}) Tag() string {{ return value.tag }}"
    )
    .unwrap();
    for (index, variant) in ty.variants.iter().enumerate() {
        let tag = &variant.name;
        match &variant.payload {
            None => writeln!(
                out,
                "\nfunc ({name}) New{tag}() {name} {{ return {name}{{tag: \"{tag}\"}} }}"
            )
            .unwrap(),
            Some(payload) => {
                let go = payload.go();
                writeln!(out, "\nfunc ({name}) New{tag}(value {go}) {name} {{\n\treturn {name}{{tag: \"{tag}\", value{index}: value}}\n}}\n\nfunc (value {name}) As{tag}() ({go}, bool) {{\n\treturn value.value{index}, value.tag == \"{tag}\"\n}}").unwrap();
            }
        }
    }

    if compounds {
        compound::emit_go_enum_codecs(out, ty);
        return;
    }

    writeln!(
        out,
        "\nfunc (value {name}) bridgeCheck(budget *int) bool {{\n\tswitch value.tag {{"
    )
    .unwrap();
    for (index, variant) in ty.variants.iter().enumerate() {
        writeln!(out, "\tcase \"{}\":", variant.name).unwrap();
        if let Some(payload) = &variant.payload {
            emit_go_check(
                out,
                payload,
                &format!("value.value{index}"),
                None,
                "*budget",
                "\t\t",
                "false",
            );
        }
        out.push_str("\t\treturn true\n");
    }
    out.push_str("\t}\n\treturn false\n}\n");

    writeln!(
        out,
        "\nfunc (value {name}) MarshalJSON() ([]byte, error) {{\n\tswitch value.tag {{"
    )
    .unwrap();
    for (index, variant) in ty.variants.iter().enumerate() {
        writeln!(out, "\tcase \"{}\":", variant.name).unwrap();
        if let Some(payload) = &variant.payload {
            let suffix = if payload.is_i64() { ",string" } else { "" };
            writeln!(out, "\t\treturn json.Marshal(struct {{\n\t\t\tTag string `json:\"tag\"`\n\t\t\tValue {} `json:\"value{suffix}\"`\n\t\t}}{{Tag: value.tag, Value: value.value{index}}})", payload.go()).unwrap();
        } else {
            writeln!(
                out,
                "\t\treturn []byte(`{{\"tag\":\"{}\"}}`), nil",
                variant.name
            )
            .unwrap();
        }
    }
    out.push_str("\t}\n\treturn nil, errBridge\n}\n");

    writeln!(
        out,
        r#"
func (value *{name}) UnmarshalJSON(data []byte) error {{
    fields, err := bridgeReadObject(data, true, "tag", "value")
    if err != nil {{
        fields, err = bridgeObject(data, "tag")
        if err != nil {{
            return err
        }}
    }}
    var tag string
    if json.Unmarshal(fields["tag"], &tag) != nil {{
        return errBridge
    }}
    raw, hasPayload := fields["value"]
    _ = raw
    switch tag {{"#
    )
    .unwrap();
    for variant in &ty.variants {
        let tag = &variant.name;
        writeln!(out, "\tcase \"{tag}\":").unwrap();
        if let Some(payload) = &variant.payload {
            writeln!(
                out,
                "\t\tif !hasPayload {{\n\t\t\treturn errBridge\n\t\t}}\n\t\tvar itemValue {}",
                payload.go()
            )
            .unwrap();
            emit_go_value(out, payload, "raw", "itemValue", "\t\t", "errBridge", true);
            writeln!(out, "\t\t*value = {name}{{}}.New{tag}(itemValue)").unwrap();
        } else {
            writeln!(out, "\t\tif hasPayload {{\n\t\t\treturn errBridge\n\t\t}}\n\t\t*value = {name}{{}}.New{tag}()").unwrap();
        }
    }
    out.push_str("\tdefault:\n\t\treturn errBridge\n\t}\n\treturn nil\n}\n");
}

fn emit_go_error_codes(out: &mut String, method: &Method, indent: &str, failure: &str) {
    if !method.errors.is_empty() {
        let codes: Vec<_> = method
            .errors
            .iter()
            .map(|code| format!("remote.Code != \"{code}\""))
            .collect();
        writeln!(
            out,
            "{indent}if {} {{\n{indent}\treturn {failure}\n{indent}}}",
            codes.join(" && ")
        )
        .unwrap();
    }
}

impl Bridge {
    pub fn go_host(&self) -> Result<String, Diagnostic> {
        check_records(
            &self.interface,
            &[
                "BridgeClient",
                "NewBridgeClient",
                "ErrBridgeDenied",
                "ErrBridgeLimit",
                "ErrBridgeRequest",
                "ErrBridgeProtocol",
            ],
        )?;
        let mut out = go_source(include_str!("bridge_host.go.in"));
        let compounds = self.needs_composite_codecs();
        if compounds {
            compound::emit_go_codecs(&mut out, self);
        } else {
            emit_i32_decoder(
                &mut out,
                self.interface
                    .methods
                    .iter()
                    .map(|method| &method.result.record)
                    .chain(self.records().filter(|record| {
                        record.fields.iter().any(|field| {
                            field.ty.is_option()
                                || matches!(field.ty, FieldType::Compound(Compound::Enum(_)))
                        })
                    })),
            );
        }
        writeln!(out, "\nconst BridgeDigest = \"{}\"\n", self.digest).unwrap();
        self.emit_go_records(&mut out, compounds);
        for method in &self.interface.methods {
            let request = &method.params.record;
            let reply = &method.result.record;
            let result = &reply.name;
            writeln!(out, "func (client *BridgeClient) {}(ctx context.Context, request {}, timeout time.Duration) ({result}, error) {{", exported(&method.name), request.name).unwrap();
            let input = if compounds {
                writeln!(out, "\tbudget := bridgeFrameLimit\n\tencoded, valid := bridgeEncodeRecord{}(request, &budget)\n\tif !valid {{\n\t\treturn {result}{{}}, ErrBridgeRequest\n\t}}", request.name).unwrap();
                "encoded"
            } else {
                emit_go_bounds(
                    &mut out,
                    request,
                    "request",
                    "\t",
                    &format!("{result}{{}}, ErrBridgeRequest"),
                );
                "request"
            };
            writeln!(
                out,
                "\tenvelope, err := client.call(ctx, timeout, \"{}\", {input})",
                method.name
            )
            .unwrap();
            writeln!(
                out,
                r#"	if err != nil {{
		return {result}{{}}, err
	}}
	var tag string
	if json.Unmarshal(envelope["tag"], &tag) != nil {{
		return {result}{{}}, ErrBridgeProtocol
	}}
	if tag == "Err" {{
		remote, err := bridgeRemote(envelope["value"])
		if err != nil {{
			return {result}{{}}, err
		}}"#
            )
            .unwrap();
            let failure = format!("{result}{{}}, ErrBridgeProtocol");
            emit_go_error_codes(&mut out, method, "\t\t", &failure);
            writeln!(out, "\t\treturn {result}{{}}, remote\n\t}}\n\tif tag != \"Ok\" {{\n\t\treturn {failure}\n\t}}").unwrap();
            if compounds {
                writeln!(out, "\treply, valid := bridgeDecodeRecord{result}(envelope[\"value\"])\n\tif !valid {{\n\t\treturn {failure}\n\t}}").unwrap();
            } else {
                emit_go_decode(
                    &mut out,
                    reply,
                    "reply",
                    "envelope[\"value\"]",
                    "\t",
                    &format!("{result}{{}}"),
                );
                emit_go_bounds(&mut out, reply, "reply", "\t", &failure);
            }
            out.push_str("\treturn reply, nil\n}\n\n");
        }
        Ok(out)
    }

    pub fn scatto_worker(&self) -> Result<String, Diagnostic> {
        check_records(&self.interface, &["BridgeOutcome"])?;
        let mut out =
            include_str!("bridge_scatto_worker.sctt.in").replace("{{DIGEST}}", &self.digest);
        out.push('\n');
        out.push_str(FITS_BYTES);
        self.emit_optional_byte_check(&mut out);
        self.emit_scatto_records(&mut out);
        let compounds = self.needs_composite_codecs();
        if compounds {
            compound::emit_scatto_limits(&mut out, self);
        }
        for method in &self.interface.methods {
            let name = &method.name;
            let request = &method.params.record;
            let response = &method.result.record;
            let reply = &response.name;
            writeln!(
                out,
                r#"
pub fn read_{name}() -> Result<{}, String> effects [Env, FileRead] {{
    if method() != "{name}" {{
        return Err("unexpected worker interface or method")
    }}
    let decoded: Result<{}, String> = match json.decode_service_request<{}>(request_body()) {{
        Ok(value) => Ok(value),
        Err(_) => Err("invalid worker request"),
    }}
    let request = decoded?"#,
                request.name, request.name, request.name
            )
            .unwrap();
            if compounds {
                if request.has_limits() {
                    writeln!(out, "    if !bridge_fits_{}(request) {{\n        return Err(\"worker request exceeds a field limit\")\n    }}", request.name).unwrap();
                }
            } else {
                for field in &request.fields {
                    if let Some(check) = field.scatto_limit("request") {
                        writeln!(out, "    if !{check} {{\n        return Err(\"worker request exceeds a field limit\")\n    }}").unwrap();
                    }
                }
            }
            let reply_check = if compounds && response.has_limits() {
                format!(
                    "    let valid = match reply {{\n        Ok(value) => bridge_fits_{reply}(value),\n        Err(_) => true,\n    }}\n    if !valid {{\n        return\n    }}\n"
                )
            } else {
                String::new()
            };
            writeln!(
                out,
                r#"    return Ok(request)
}}

pub fn write_{name}(reply: Result<{reply}, BridgeError>) -> Unit effects [Console] {{
{reply_check}    let outcome: BridgeOutcome<{reply}> = match reply {{
        Ok(value) => BridgeOutcome.Ok(value),
        Err(error) => BridgeOutcome.Err(error),
    }}
    return match json.encode_service(outcome) {{
        Ok(line) => io.print(line),
        Err(_) => (),
    }}
}}"#
            )
            .unwrap();
        }
        Ok(out)
    }
}
