use std::process::Command;
use std::time::Duration;

use serde::Deserialize;

use crate::adapter_manifest::{NativeAdapterTarget, valid_symbol_name};
use crate::process::{ProcessError, run_with_input};

use super::{BindingDiagnostic, ByteSpan, CDeclaration, CSignature};

const SCALAR_PRELUDE: &str = concat!(
    "typedef __INT8_TYPE__ int8_t; typedef __UINT8_TYPE__ uint8_t;\n",
    "typedef __INT16_TYPE__ int16_t; typedef __UINT16_TYPE__ uint16_t;\n",
    "typedef __INT32_TYPE__ int32_t; typedef __UINT32_TYPE__ uint32_t;\n",
    "typedef __INT64_TYPE__ int64_t; typedef __UINT64_TYPE__ uint64_t;\n",
    "_Static_assert(__SIZEOF_FLOAT__ == 4 && __SIZEOF_DOUBLE__ == 8, \"Unsupported float widths\");\n",
);
const MAX_AST_BYTES: usize = 2 * 1024 * 1024;
const MAX_DECLARATIONS: usize = 512;

pub(super) fn inspect(
    source: &str,
    target: NativeAdapterTarget,
) -> Result<Vec<CDeclaration>, BindingDiagnostic> {
    let input = snapshot(source)?;
    let mut command = Command::new("/usr/bin/clang");
    command
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LC_ALL", "C")
        .args([
            "--no-default-config",
            "-fsyntax-only",
            "-fno-color-diagnostics",
            "-fno-caret-diagnostics",
            "-ferror-limit=1",
            "-ffreestanding",
            "-fno-builtin",
            "-fno-modules",
            "-fno-trigraphs",
            "-nostdinc",
            "-pedantic-errors",
            "-Wno-strict-prototypes",
            "-Werror=unknown-attributes",
            "-Werror=ignored-attributes",
            "-std=c17",
            "-Xclang",
            "-ast-dump=json",
            "-x",
            "c",
            "-target",
        ])
        .arg(target.to_string())
        .arg("-");
    let outcome =
        run_with_input(command, Duration::from_secs(5), input, MAX_AST_BYTES).map_err(|error| {
            let (code, message) = match &error {
                ProcessError::Spawn(source) if source.kind() == std::io::ErrorKind::NotFound => (
                    "bind.clang_unavailable",
                    "install the developer Clang at /usr/bin/clang".to_owned(),
                ),
                _ => ("bind.clang_failed", error.to_string()),
            };
            header_error(code, message, None)
        })?;
    if outcome.timed_out {
        return Err(header_error(
            "bind.clang_limit",
            "Clang exceeded the five-second parsing limit",
            None,
        ));
    }
    if !outcome.status.success() {
        let stderr = String::from_utf8_lossy(&outcome.stderr);
        if let Some((span, message)) = clang_source_error(&stderr, source) {
            return Err(header_error("bind.c_syntax", message, Some(span)));
        }
        let message = stderr
            .lines()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("Clang exited without a diagnostic");
        return Err(header_error("bind.clang_failed", message, None));
    }
    if outcome.stdout_truncated {
        return Err(header_error(
            "bind.clang_limit",
            "the Clang AST exceeds 2 MiB",
            None,
        ));
    }
    let ast: AstNode = serde_json::from_slice(&outcome.stdout).map_err(|error| {
        header_error(
            "bind.clang_ast",
            format!("cannot read the Clang AST: {error}"),
            None,
        )
    })?;
    if ast.kind != "TranslationUnitDecl" {
        return Err(header_error(
            "bind.clang_ast",
            "Clang did not return a translation unit",
            None,
        ));
    }
    let mut declarations = Vec::new();
    for node in ast.inner {
        let Some(span) = node.span(source.len()) else {
            continue;
        };
        if declarations.len() == MAX_DECLARATIONS {
            return Err(header_error(
                "bind.header_limit",
                "the header declares more than 512 items",
                Some(span),
            ));
        }
        let (signature, diagnostic) = match node.signature(span) {
            Ok(signature) => (Some(signature), None),
            Err(diagnostic) => (None, Some(diagnostic)),
        };
        declarations.push(CDeclaration {
            name: node.name,
            kind: node.kind,
            span,
            signature,
            diagnostic,
        });
    }
    Ok(declarations)
}

fn header_error(
    code: &'static str,
    message: impl Into<String>,
    span: Option<ByteSpan>,
) -> BindingDiagnostic {
    BindingDiagnostic::new(code, message, "header", span)
}

// Directive lines are replaced with spaces so Clang sees the original offsets.
// The only types added to the isolated unit come from target-defined scalars.
fn snapshot(source: &str) -> Result<Vec<u8>, BindingDiagnostic> {
    let bytes = source.as_bytes();
    for (index, byte) in bytes.iter().copied().enumerate() {
        if byte == 0 || (byte == b'\r' && bytes.get(index + 1) != Some(&b'\n')) {
            return Err(header_error(
                "bind.header_encoding",
                "use UTF-8 with LF or CRLF line endings",
                Some(ByteSpan::at(index)),
            ));
        }
        if byte == b'\\'
            && bytes[index + 1..]
                .iter()
                .copied()
                .find(|byte| !matches!(byte, b' ' | b'\t' | b'\x0b' | b'\x0c'))
                .is_some_and(|byte| matches!(byte, b'\r' | b'\n'))
        {
            return Err(header_error(
                "bind.preprocessor",
                "line splices are outside the scalar header profile",
                Some(ByteSpan::at(index)),
            ));
        }
    }

    let mut prepared = bytes.to_vec();
    let mut index = 0;
    while index < bytes.len() {
        match &bytes[index..] {
            [b'/', b'/', rest @ ..] => {
                index += 2 + rest
                    .iter()
                    .position(|byte| *byte == b'\n')
                    .unwrap_or(rest.len());
            }
            [b'/', b'*', rest @ ..] => {
                let end = rest
                    .windows(2)
                    .position(|pair| pair == b"*/")
                    .ok_or_else(|| {
                        header_error(
                            "bind.c_syntax",
                            "unterminated block comment",
                            Some(ByteSpan {
                                start: index,
                                end: bytes.len(),
                            }),
                        )
                    })?;
                index += end + 4;
            }
            [quote @ (b'"' | b'\''), ..] => {
                let quote = *quote;
                index += 1;
                while let Some(&byte) = bytes.get(index) {
                    index += 1;
                    if byte == quote || byte == b'\n' {
                        break;
                    }
                    if byte == b'\\' && index < bytes.len() {
                        index += 1;
                    }
                }
            }
            [b'%', b':', ..] => {
                return Err(header_error(
                    "bind.preprocessor",
                    "preprocessor digraphs are outside the scalar header profile",
                    Some(ByteSpan {
                        start: index,
                        end: index + 2,
                    }),
                ));
            }
            [b'#', rest @ ..] => {
                let end = index
                    + 1
                    + rest
                        .iter()
                        .position(|byte| *byte == b'\n' || *byte == b'\r')
                        .unwrap_or(rest.len());
                let directive = &source[index + 1..end];
                let mut words = directive.split_ascii_whitespace();
                if !matches!(
                    (words.next(), words.next(), words.next()),
                    (Some("include"), Some("<stdint.h>"), None)
                        | (Some("pragma"), Some("once"), None)
                ) {
                    return Err(header_error(
                        "bind.preprocessor",
                        "the scalar header profile accepts only #include <stdint.h> and #pragma once",
                        Some(ByteSpan { start: index, end }),
                    ));
                }
                let line_start = bytes[..index]
                    .iter()
                    .rposition(|byte| *byte == b'\n')
                    .map_or(0, |position| position + 1);
                if !bytes[line_start..index]
                    .iter()
                    .all(|byte| matches!(byte, b' ' | b'\t'))
                {
                    return Err(header_error(
                        "bind.preprocessor",
                        "a permitted directive must start its own line",
                        Some(ByteSpan { start: index, end }),
                    ));
                }
                prepared[index..end].fill(b' ');
                index = end;
            }
            [byte, ..] if byte.is_ascii_alphabetic() || *byte == b'_' => {
                let end = index
                    + bytes[index..]
                        .iter()
                        .take_while(|byte| byte.is_ascii_alphanumeric() || **byte == b'_')
                        .count();
                if matches!(&source[index..end], "_Pragma" | "__pragma") {
                    return Err(header_error(
                        "bind.preprocessor",
                        "pragma expressions are outside the scalar header profile",
                        Some(ByteSpan { start: index, end }),
                    ));
                }
                index = end;
            }
            _ => index += 1,
        }
    }
    let mut input = Vec::with_capacity(SCALAR_PRELUDE.len() + prepared.len());
    input.extend_from_slice(SCALAR_PRELUDE.as_bytes());
    input.extend_from_slice(&prepared);
    Ok(input)
}

fn clang_source_error<'a>(stderr: &'a str, source: &str) -> Option<(ByteSpan, &'a str)> {
    let prefix_lines = SCALAR_PRELUDE.lines().count();
    for diagnostic in stderr.lines() {
        let Some(location) = diagnostic.strip_prefix("<stdin>:") else {
            continue;
        };
        let mut fields = location.splitn(3, ':');
        let line = fields.next()?.parse::<usize>().ok()?;
        let column = fields.next()?.parse::<usize>().ok()?;
        let Some(message) = fields.next()?.trim_start().strip_prefix("error: ") else {
            continue;
        };
        let line = line.checked_sub(prefix_lines + 1)?;
        let column = column.checked_sub(1)?;
        let prior_bytes: usize = source.split_inclusive('\n').take(line).map(str::len).sum();
        let offset = prior_bytes.checked_add(column)?.min(source.len());
        return Some((
            ByteSpan {
                start: offset,
                end: (offset + 1).min(source.len()),
            },
            message,
        ));
    }
    None
}

#[derive(Deserialize)]
struct AstNode {
    kind: String,
    name: Option<String>,
    loc: Option<AstLocation>,
    range: Option<AstRange>,
    #[serde(rename = "type")]
    ty: Option<AstType>,
    #[serde(default)]
    inner: Vec<AstNode>,
    #[serde(default)]
    variadic: bool,
    #[serde(default)]
    inline: bool,
    #[serde(rename = "storageClass")]
    storage_class: Option<String>,
}

#[derive(Deserialize)]
struct AstLocation {
    offset: Option<usize>,
    #[serde(rename = "tokLen", default)]
    token_length: usize,
    #[serde(rename = "expansionLoc")]
    expansion: Option<Box<AstLocation>>,
}

impl AstLocation {
    fn token(&self) -> Option<ByteSpan> {
        let location = self.expansion.as_deref().unwrap_or(self);
        let start = location.offset?.checked_sub(SCALAR_PRELUDE.len())?;
        Some(ByteSpan {
            start,
            end: start.checked_add(location.token_length)?,
        })
    }
}

#[derive(Deserialize)]
struct AstRange {
    begin: AstLocation,
    end: AstLocation,
}

#[derive(Deserialize)]
struct AstType {
    #[serde(rename = "qualType")]
    spelling: String,
}

impl AstNode {
    fn span(&self, source_len: usize) -> Option<ByteSpan> {
        let token = self.loc.as_ref()?.token()?;
        if let Some(range) = &self.range
            && let (Some(begin), Some(end)) = (range.begin.token(), range.end.token())
            && begin.start <= token.start
            && token.end <= end.end
            && end.end <= source_len
        {
            return Some(ByteSpan {
                start: begin.start,
                end: end.end,
            });
        }
        (token.end <= source_len).then_some(token)
    }

    fn signature(&self, span: ByteSpan) -> Result<CSignature, BindingDiagnostic> {
        let reject = |code, message| header_error(code, message, Some(span));
        if self.kind != "FunctionDecl" {
            return Err(reject(
                "bind.declaration_kind",
                "the scalar profile supports function prototypes",
            ));
        }
        if self
            .name
            .as_deref()
            .is_none_or(|name| !valid_symbol_name(name))
        {
            return Err(reject(
                "bind.symbol_name",
                "use a lowercase adapter symbol name of at most 96 bytes",
            ));
        }
        if self.inline || !matches!(self.storage_class.as_deref(), None | Some("extern")) {
            return Err(reject(
                "bind.linkage",
                "use a non-inline prototype with external linkage",
            ));
        }
        if self.variadic {
            return Err(reject(
                "bind.variadic",
                "variadic functions require a reviewed fixed-arity facade",
            ));
        }
        if self.inner.iter().any(|node| node.kind == "CompoundStmt") {
            return Err(reject(
                "bind.definition",
                "provide a prototype without a function body",
            ));
        }
        if self
            .loc
            .as_ref()
            .is_some_and(|location| location.expansion.is_some())
            || self
                .inner
                .iter()
                .any(|child| child.kind != "ParmVarDecl" || !child.inner.is_empty())
        {
            return Err(reject(
                "bind.attribute",
                "function and parameter attributes or macro expansions require review",
            ));
        }
        let spelling = self
            .ty
            .as_ref()
            .map(|ty| ty.spelling.as_str())
            .unwrap_or_default();
        let Some((result_spelling, arguments)) = spelling.split_once(" (") else {
            return Err(reject(
                "bind.unsupported_type",
                "use a fixed-width scalar return type or void",
            ));
        };
        if arguments == ")" {
            return Err(reject(
                "bind.prototype",
                "use (void) for a prototype with no parameters",
            ));
        }
        let result = if result_spelling == "void" {
            "void"
        } else {
            scalar(result_spelling).ok_or_else(|| {
                reject(
                    "bind.unsupported_type",
                    "the return type is outside the fixed-width scalar profile",
                )
            })?
        };
        let parameters = self
            .inner
            .iter()
            .map(|parameter| {
                let spelling = parameter
                    .ty
                    .as_ref()
                    .map(|ty| ty.spelling.as_str())
                    .unwrap_or_default();
                scalar(spelling).ok_or_else(|| {
                    header_error(
                        "bind.unsupported_type",
                        "the parameter requires an explicit reviewed wrapper",
                        parameter
                            .range
                            .as_ref()
                            .and_then(|range| range.begin.token())
                            .or(Some(span)),
                    )
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        if parameters.len() > 64 {
            return Err(reject(
                "bind.arity",
                "the scalar ABI profile supports at most 64 parameters",
            ));
        }
        let canonical_arguments = if self.inner.is_empty() {
            "void".to_owned()
        } else {
            self.inner
                .iter()
                .filter_map(|parameter| parameter.ty.as_ref())
                .map(|ty| ty.spelling.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        };
        if arguments.strip_suffix(')') != Some(canonical_arguments.as_str()) {
            return Err(reject(
                "bind.unsupported_type",
                "the function type or calling convention requires a reviewed facade",
            ));
        }
        Ok(CSignature { parameters, result })
    }
}

fn scalar(spelling: &str) -> Option<&'static str> {
    Some(match spelling {
        "int8_t" => "i8",
        "uint8_t" => "u8",
        "int16_t" => "i16",
        "uint16_t" => "u16",
        "int32_t" => "i32",
        "uint32_t" => "u32",
        "int64_t" => "i64",
        "uint64_t" => "u64",
        "float" => "f32",
        "double" => "f64",
        _ => return None,
    })
}
