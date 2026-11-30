use std::io::{self, Write};

use scatto_diagnostics::DiagnosticCode;
use serde_json::json;

use crate::{EXIT_INTERNAL, EXIT_USAGE};

const CODE_BYTES: usize = 5;
const EXPLAIN_SCHEMA_VERSION: u32 = 1;

pub(crate) fn parse_code(value: &str) -> Result<String, String> {
    let bytes = value.as_bytes();
    if bytes.len() != CODE_BYTES
        || bytes[0] != b'E'
        || !bytes[1..].iter().all(|byte| byte.is_ascii_digit())
    {
        return Err("diagnostic code must be E followed by exactly four ASCII digits".to_owned());
    }
    Ok(value.to_owned())
}

pub(crate) fn run(
    code: Option<&str>,
    json_output: bool,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let Some(code) = code else {
        writeln!(stderr, "scatto: explain requires a diagnostic code")?;
        return Ok(EXIT_USAGE);
    };
    let code = match parse_code(code) {
        Ok(code) => code,
        Err(error) => {
            writeln!(stderr, "scatto: {error}")?;
            return Ok(EXIT_USAGE);
        }
    };
    let Some(code) = DiagnosticCode::from_code(&code) else {
        writeln!(stderr, "scatto: unknown diagnostic code `{code}`")?;
        return Ok(EXIT_USAGE);
    };
    let Some(spec) = code.spec() else {
        writeln!(
            stderr,
            "scatto: diagnostic registry is missing entry `{}`",
            code.as_str()
        )?;
        return Ok(EXIT_INTERNAL);
    };

    if json_output {
        let value = json!({
            "schema_version": EXPLAIN_SCHEMA_VERSION,
            "code": code.as_str(),
            "condition": spec.condition,
            "expected_repair": spec.expected_repair,
        });
        writeln!(stdout, "{value}")?;
    } else {
        writeln!(stdout, "{}", code.as_str())?;
        writeln!(stdout, "condition: {}", spec.condition)?;
        writeln!(stdout, "expected repair: {}", spec.expected_repair)?;
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explain_schema_version_is_independent_from_diagnostic_reports() {
        assert_eq!(EXPLAIN_SCHEMA_VERSION, 1);
    }

    #[test]
    fn code_input_is_exactly_five_ascii_bytes() {
        assert_eq!(parse_code("E0001").as_deref(), Ok("E0001"));
        for value in [
            "",
            "E001",
            "E00001",
            "e0001",
            "X0001",
            "E00A1",
            "\u{e9}0001",
        ] {
            assert!(parse_code(value).is_err(), "{value:?}");
        }
    }
}
