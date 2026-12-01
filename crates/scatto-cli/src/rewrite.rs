use std::env;
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

use crate::{EXIT_DIAGNOSTIC, EXIT_INTERNAL, EXIT_USAGE};

const IMPORTER_ENV: &str = "SCATTO_GO_IMPORTER";
const IMPORTER_NAME: &str = "scatto-go-importer";
const IMPORTER_PROTOCOL: u64 = 2;

pub(super) fn scan(
    source: Option<&str>,
    language: Option<&str>,
    output: Option<&str>,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let (Some(source), Some("go"), Some(output)) = (source, language, output) else {
        writeln!(
            stderr,
            "scatto rewrite scan: source, --from go, and --out are required"
        )?;
        return Ok(EXIT_USAGE);
    };
    let importer = match resolve_importer() {
        Ok(importer) => importer,
        Err(message) => {
            writeln!(stderr, "scatto rewrite scan: {message}")?;
            return Ok(EXIT_USAGE);
        }
    };
    if let Err(message) = check_protocol(&importer) {
        writeln!(stderr, "scatto rewrite scan: {message}")?;
        return Ok(EXIT_DIAGNOSTIC);
    }

    let mut command = Command::new(&importer);
    command
        .env_clear()
        .env("GOPROXY", "off")
        .env("GOSUMDB", "off");
    if let Some(go_cache) = env::var_os("GOCACHE") {
        command.env("GOCACHE", go_cache);
    }
    let child = command
        .arg("scan")
        .arg("--root")
        .arg(source)
        .arg("--out")
        .arg(output)
        .output();
    let child = match child {
        Ok(child) => child,
        Err(error) => {
            writeln!(
                stderr,
                "scatto rewrite scan: cannot start importer: {error}"
            )?;
            return Ok(EXIT_INTERNAL);
        }
    };
    if !child.status.success() {
        write_child_error(stderr, &child, "Go source inventory failed")?;
        return Ok(EXIT_DIAGNOSTIC);
    }
    let summary = match parse_summary(&child) {
        Ok(summary) => summary,
        Err(message) => {
            writeln!(
                stderr,
                "scatto rewrite scan: importer returned an invalid response: {message}"
            )?;
            return Ok(EXIT_INTERNAL);
        }
    };
    writeln!(
        stdout,
        "Go syntax inventory saved to {}: {} files, {} declarations, {} blocked files (snapshot {}).",
        output, summary.files, summary.symbols, summary.blocked_files, summary.snapshot_hash,
    )?;
    writeln!(
        stdout,
        "Partial types: {} packages resolved, {} blocked; {} deterministic rewrite candidate(s) recorded in migration-ir.json. The file also lists resolved packages in dependency-first conversion order. No source was modified and behavior equivalence is unverified.",
        summary.resolved_packages, summary.blocked_packages, summary.rewrite_candidates,
    )?;
    Ok(0)
}

#[derive(Debug)]
struct ScanSummary {
    files: u64,
    symbols: u64,
    blocked_files: u64,
    resolved_packages: u64,
    blocked_packages: u64,
    rewrite_candidates: u64,
    snapshot_hash: String,
}

fn resolve_importer() -> Result<PathBuf, String> {
    if let Some(path) = env::var_os(IMPORTER_ENV) {
        return executable_file(PathBuf::from(path)).ok_or_else(|| {
            format!("{IMPORTER_ENV} does not point to a usable {IMPORTER_NAME} executable")
        });
    }
    let executable = env::current_exe()
        .map_err(|error| format!("cannot locate the Scatto executable: {error}"))?;
    if let Some(parent) = executable.parent() {
        let sibling = parent.join(importer_file_name());
        if let Some(path) = executable_file(sibling) {
            return Ok(path);
        }
    }
    if let Some(path_value) = env::var_os("PATH") {
        for directory in env::split_paths(&path_value) {
            if let Some(path) = executable_file(directory.join(importer_file_name())) {
                return Ok(path);
            }
        }
    }
    Err(format!(
        "{IMPORTER_NAME} is not installed; place it beside `scatto`, add it to PATH, or set {IMPORTER_ENV}"
    ))
}

fn importer_file_name() -> OsString {
    let mut name = OsString::from(IMPORTER_NAME);
    if cfg!(windows) {
        name.push(".exe");
    }
    name
}

fn executable_file(path: PathBuf) -> Option<PathBuf> {
    let metadata = std::fs::metadata(&path).ok()?;
    if !metadata.is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return None;
        }
    }
    Some(path)
}

fn check_protocol(importer: &Path) -> Result<(), String> {
    let output = Command::new(importer)
        .env_clear()
        .arg("--version")
        .arg("--json")
        .output()
        .map_err(|error| format!("cannot query importer version: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "importer version check failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let value: Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("invalid importer version JSON: {error}"))?;
    if value.get("schema").and_then(Value::as_u64) != Some(1)
        || value.get("name").and_then(Value::as_str) != Some(IMPORTER_NAME)
        || value.get("protocol").and_then(Value::as_u64) != Some(IMPORTER_PROTOCOL)
        || value.get("version").and_then(Value::as_str).is_none()
    {
        return Err(format!(
            "expected {IMPORTER_NAME} protocol {IMPORTER_PROTOCOL}"
        ));
    }
    Ok(())
}

fn parse_summary(output: &Output) -> Result<ScanSummary, String> {
    let value: Value =
        serde_json::from_slice(&output.stdout).map_err(|error| format!("invalid JSON: {error}"))?;
    parse_summary_value(&value)
}

fn parse_summary_value(value: &Value) -> Result<ScanSummary, String> {
    if value.get("schema").and_then(Value::as_u64) != Some(2)
        || value.get("status").and_then(Value::as_str) != Some("scanned")
    {
        return Err("schema or status does not match protocol v2".to_owned());
    }
    let snapshot_hash = value
        .get("snapshot_hash")
        .and_then(Value::as_str)
        .filter(|value| value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or_else(|| "snapshot_hash must be 64 hexadecimal characters".to_owned())?
        .to_owned();
    let number = |name| {
        value
            .get(name)
            .and_then(Value::as_u64)
            .ok_or_else(|| format!("{name} must be a nonnegative integer"))
    };
    Ok(ScanSummary {
        files: number("files")?,
        symbols: number("symbols")?,
        blocked_files: number("blocked_files")?,
        resolved_packages: number("resolved_packages")?,
        blocked_packages: number("blocked_packages")?,
        rewrite_candidates: number("rewrite_candidates")?,
        snapshot_hash,
    })
}

fn write_child_error(stderr: &mut impl Write, child: &Output, summary: &str) -> io::Result<()> {
    let detail = String::from_utf8_lossy(&child.stderr);
    let detail = detail.trim();
    if detail.is_empty() {
        writeln!(
            stderr,
            "scatto rewrite scan: {summary} (exit {})",
            child.status
        )
    } else {
        writeln!(stderr, "scatto rewrite scan: {summary}: {detail}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_summary_requires_protocol_and_snapshot_identity() {
        let value = serde_json::json!({
            "schema": 2,
            "status": "scanned",
            "snapshot_hash": "a".repeat(64),
            "files": 2,
            "symbols": 3,
            "blocked_files": 1,
            "resolved_packages": 1,
            "blocked_packages": 0,
            "rewrite_candidates": 1
        });
        let summary = parse_summary_value(&value).expect("valid summary");
        assert_eq!(summary.files, 2);
        assert_eq!(summary.symbols, 3);
        assert_eq!(summary.blocked_files, 1);
        assert_eq!(summary.rewrite_candidates, 1);

        let invalid = serde_json::json!({
            "schema": 1,
            "status": "scanned",
            "snapshot_hash": "not-a-hash",
            "files": 2,
            "symbols": 3,
            "blocked_files": 0
        });
        assert!(parse_summary_value(&invalid).is_err());
    }
}
