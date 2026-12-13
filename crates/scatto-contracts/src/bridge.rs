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

#[derive(Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
struct Record {
    name: String,
    fields: Vec<Field>,
}

#[derive(Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
struct Field {
    name: String,
    #[serde(rename = "type")]
    ty: FieldType,
    max_bytes: Option<u32>,
}

#[derive(Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(untagged)]
enum FieldType {
    Scalar(Scalar),
    Compound(Compound),
}

#[derive(Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
enum Compound {
    Array(Box<FieldType>),
    Map(Box<FieldType>),
    Option(Box<FieldType>),
    Record(Record),
}

#[derive(Deserialize, PartialEq, Eq, PartialOrd, Ord, Clone, Copy)]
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
    records: &mut BTreeMap<&'a str, &'a Record>,
    reserved: &[&str],
) -> Result<(), Diagnostic> {
    if reserved.contains(&record.name.as_str()) {
        return Err(Diagnostic::new(
            format!("{path}/name"),
            "bridge.record",
            "choose a record name outside the generated binding API",
        ));
    }
    if matches!(
        record.name.as_str(),
        "BridgeHandler" | "ServeBridge" | "BridgeError" | "BridgeDigest"
    ) || records
        .insert(&record.name, record)
        .is_some_and(|existing| existing != record)
    {
        return Err(Diagnostic::new(
            format!("{path}/name"),
            "bridge.record",
            "use an uppercase record identifier with one consistent definition",
        ));
    }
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
    records: &mut BTreeMap<&'a str, &'a Record>,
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
                    "bridge.type",
                    "nested Option has an ambiguous null representation",
                ));
            }
            validate_type(item, &format!("{path}/option"), records, reserved)
        }
        FieldType::Compound(Compound::Record(record)) => {
            validate_record(record, &format!("{path}/record"), records, reserved)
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

    fn records(&self) -> impl Iterator<Item = &Record> {
        fn visit<'a>(
            record: &'a Record,
            names: &mut BTreeSet<&'a str>,
            records: &mut Vec<&'a Record>,
        ) {
            if names.insert(&record.name) {
                records.push(record);
                for field in &record.fields {
                    if let Some(record) = field.ty.nested_record() {
                        visit(record, names, records);
                    }
                }
            }
        }
        let mut names = BTreeSet::new();
        let mut records = Vec::new();
        for method in &self.interface.methods {
            visit(&method.params.record, &mut names, &mut records);
            visit(&method.result.record, &mut names, &mut records);
        }
        records.into_iter()
    }

    fn has_compounds(&self) -> bool {
        self.records().any(|r| {
            r.fields
                .iter()
                .any(|f| matches!(f.ty, FieldType::Compound(_)))
        })
    }

    fn emit_scatto_records(&self, out: &mut String) {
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
        self.emit_scatto_records(&mut out);
        let compounds = self.has_compounds();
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
        if let Some(limit) = field.max_bytes {
            writeln!(out, "    if !fits_bytes({value}.{}, {limit}) {{\n        return Err((ProcessError.{error}, 0, \"\"))\n    }}",field.name).unwrap();
        }
    }
}

impl Bridge {
    fn emit_go_records(&self, out: &mut String) {
        for record in self.records() {
            writeln!(out, "type {} struct {{", record.name).unwrap();
            for field in &record.fields {
                let suffix = if field.ty == FieldType::Scalar(Scalar::I64) {
                    ",string"
                } else {
                    ""
                };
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
        let compounds = self.has_compounds();
        if compounds {
            compound::emit_go_codecs(&mut out, self);
        } else {
            emit_i32_decoder(
                &mut out,
                self.interface
                    .methods
                    .iter()
                    .map(|method| &method.params.record),
            );
        }
        writeln!(out, "\nconst BridgeDigest = \"{}\"\n", self.digest).unwrap();
        self.emit_go_records(&mut out);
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
    let strings: Vec<_> = record
        .fields
        .iter()
        .filter(|field| field.ty == FieldType::Scalar(Scalar::String))
        .collect();
    if strings.is_empty() {
        return;
    }
    writeln!(out, "{indent}{value}Budget := bridgeFrameLimit").unwrap();
    for field in strings {
        let access = format!("{value}.{}", exported(&field.name));
        let extra = field
            .max_bytes
            .map(|n| format!(" || len({access}) > {n}"))
            .unwrap_or_default();
        writeln!(out, "{indent}if len({access}) > {value}Budget{extra} || !utf8.ValidString({access}) {{\n{indent}\treturn {failure}\n{indent}}}\n{indent}{value}Budget -= len({access})").unwrap();
    }
}

fn go_source(template: &str) -> String {
    template
        .replace("{{BRIDGE_ESCAPES}}", include_str!("bridge_escapes.go.in"))
        .replace("{{BRIDGE_OBJECT}}", include_str!("bridge_wire.go.in"))
}

fn emit_i32_decoder<'a>(out: &mut String, mut decoded: impl Iterator<Item = &'a Record>) {
    if decoded.any(|record| {
        record
            .fields
            .iter()
            .any(|field| field.ty == FieldType::Scalar(Scalar::I32))
    }) {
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
    writeln!(out, "{indent}fields, err := bridgeObject({raw}, {})\n{indent}if err != nil {{\n{indent}\treturn {failure}, err\n{indent}}}\n{indent}var {target} {}", fields.join(", "), record.name).unwrap();
    for field in &record.fields {
        let raw = format!("fields[\"{}\"]", field.name);
        let access = format!("{target}.{}", exported(&field.name));
        let invalid = match &field.ty {
            FieldType::Scalar(Scalar::I32) => format!("!bridgeInt32({raw}, &{access})"),
            FieldType::Scalar(Scalar::I64) => format!("!bridgeInt64({raw}, &{access})"),
            FieldType::Scalar(Scalar::String | Scalar::Bool) => {
                format!("json.Unmarshal({raw}, &{access}) != nil")
            }
            FieldType::Compound(_) => unreachable!("compound decoder uses typed record helpers"),
        };
        writeln!(
            out,
            "{indent}if {invalid} {{\n{indent}\treturn {failure}, errBridge\n{indent}}}"
        )
        .unwrap();
    }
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
        let compounds = self.has_compounds();
        if compounds {
            compound::emit_go_codecs(&mut out, self);
        } else {
            emit_i32_decoder(
                &mut out,
                self.interface
                    .methods
                    .iter()
                    .map(|method| &method.result.record),
            );
        }
        writeln!(out, "\nconst BridgeDigest = \"{}\"\n", self.digest).unwrap();
        self.emit_go_records(&mut out);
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
        self.emit_scatto_records(&mut out);
        let compounds = self.has_compounds();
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
                    if let Some(limit) = field.max_bytes {
                        writeln!(out, "    if !fits_bytes(request.{}, {limit}) {{\n        return Err(\"worker request exceeds a field limit\")\n    }}", field.name).unwrap();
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
