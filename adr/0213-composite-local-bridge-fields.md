# ADR 0213 · Composite fields in generated local bridges

Status — implemented for X3.3 under D249.

## Context and decision

Extend `type` in bridge IDL v1 with single-key objects. Use
`{"array": T}` for `Array<T>`, `{"map": T}` for `Map<String,T>`,
`{"option": T}` for `Option<T>`, and
`{"record": {"name": "Name", "fields": [...]}}` for a public nested
record. The forms can compose with each other and with the scalars and enums of
[ADR 0218](0218-bridge-options-and-nested-enums.md). Enum payloads can use
any of these forms. Records and enums share one type namespace.
Repeated record names require identical definitions throughout the IDL.
An immediate Option of Option is rejected because both None values would
serialize as null. The existing document, depth and field bounds apply.

All four binding targets use these shapes. Go maps the types to slices,
string-keyed maps, pointers and named structs. Nil slices and maps encode
as empty collections. Nil option pointers encode as explicit null.
Record fields remain mandatory, including options. The Go decoders check
closed records and duplicate decoded object keys at every supported
object layer. I64 strings and exact I32 JSON numbers keep their existing
semantics at every depth. String and optional String byte constraints also apply within nested
records. Scatto uses the ServiceContract codecs of ADR 0173.

## Alternatives and consequences

Using Go's default JSON decoding for compound values would lose duplicate
key detection, exact number checks and the distinction between absent
fields and null. Generated typed decoders check the field structure
before dispatch. Encoders normalize containers under an allocation
budget and the existing transport checks the serialized frame size.

The v1 schema, ABI, framing and digest rules stay in force. IDLs using
only the previously supported field types keep their code generation path.
Direct options of options, recursive references and a separate
catalog of reusable type references are outside this slice.

## Verification and migration

One fixture tests native Scatto to Go and Go to native Scatto with the same
nested IDL, including both integer widths, explicit null, empty collections
and nested Unicode strings. Negative fixtures cover invalid IDLs, duplicate
keys, malformed nested fields and constraint violations. Regenerate both
bindings from the changed IDL before using the composite forms.
