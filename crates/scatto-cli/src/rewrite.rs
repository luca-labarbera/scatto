use std::env;
use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value, json};

use crate::{EXIT_DIAGNOSTIC, EXIT_INTERNAL, EXIT_USAGE};

const IMPORTER_ENV: &str = "SCATTO_GO_IMPORTER";
const IMPORTER_NAME: &str = "scatto-go-importer";
const IMPORTER_PROTOCOL: u64 = 2;
const MAX_PLAN_ARTIFACT_BYTES: u64 = 128 * 1024 * 1024;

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

pub(super) fn plan(
    migration_directory: Option<&str>,
    json_output: bool,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let Some(directory) = migration_directory else {
        writeln!(
            stderr,
            "scatto rewrite plan: migration directory is required"
        )?;
        return Ok(EXIT_USAGE);
    };
    let supplied = PathBuf::from(directory);
    match fs::symlink_metadata(&supplied) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            writeln!(
                stderr,
                "scatto rewrite plan: symlink directories are not allowed"
            )?;
            return Ok(EXIT_USAGE);
        }
        Ok(metadata) if !metadata.is_dir() => {
            writeln!(stderr, "scatto rewrite plan: path is not a directory")?;
            return Ok(EXIT_USAGE);
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            writeln!(stderr, "scatto rewrite plan: directory does not exist")?;
            return Ok(EXIT_USAGE);
        }
        Err(error) => {
            writeln!(
                stderr,
                "scatto rewrite plan: cannot inspect directory: {error}"
            )?;
            return Ok(EXIT_USAGE);
        }
        _ => {}
    }
    let directory = match fs::canonicalize(&supplied) {
        Ok(path) => path,
        Err(error) => {
            writeln!(
                stderr,
                "scatto rewrite plan: cannot resolve directory: {error}"
            )?;
            return Ok(EXIT_USAGE);
        }
    };
    let artifacts = match read_plan_artifacts(&directory) {
        Ok(artifacts) => artifacts,
        Err(message) => {
            writeln!(stderr, "scatto rewrite plan: {message}")?;
            return Ok(EXIT_DIAGNOSTIC);
        }
    };
    let report = match build_plan_report(&artifacts.0, &artifacts.1, &artifacts.2) {
        Ok(report) => report,
        Err(message) => {
            writeln!(
                stderr,
                "scatto rewrite plan: migration artifacts are inconsistent: {message}"
            )?;
            return Ok(EXIT_DIAGNOSTIC);
        }
    };
    if json_output {
        writeln!(stdout, "{report}")?;
    } else {
        write_plan_human(&report, stdout)?;
    }
    Ok(0)
}

fn read_plan_artifacts(directory: &Path) -> Result<(Value, Value, Value), String> {
    let read = |name: &str| -> Result<Value, String> {
        let path = directory.join(name);
        let metadata = fs::symlink_metadata(&path)
            .map_err(|error| format!("cannot inspect {name}: {error}"))?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(format!("{name} must be a regular non-symlink file"));
        }
        if metadata.len() > MAX_PLAN_ARTIFACT_BYTES {
            return Err(format!("{name} exceeds the 128 MiB plan-input limit"));
        }
        let bytes = fs::read(&path).map_err(|error| format!("cannot read {name}: {error}"))?;
        serde_json::from_slice(&bytes).map_err(|error| format!("{name} is invalid JSON: {error}"))
    };
    Ok((
        read("manifest.json")?,
        read("inventory.json")?,
        read("migration-ir.json")?,
    ))
}

fn build_plan_report(manifest: &Value, inventory: &Value, ir: &Value) -> Result<Value, String> {
    if manifest.get("schema").and_then(Value::as_u64) != Some(1)
        || manifest.get("source_language").and_then(Value::as_str) != Some("go")
        || manifest.pointer("/importer/name").and_then(Value::as_str) != Some(IMPORTER_NAME)
        || manifest
            .pointer("/importer/protocol")
            .and_then(Value::as_u64)
            != Some(IMPORTER_PROTOCOL)
    {
        return Err("manifest does not identify a protocol-2 Go importer snapshot".to_owned());
    }
    if inventory.get("schema").and_then(Value::as_u64) != Some(1)
        || inventory.get("analysis").and_then(Value::as_str) != Some("go_syntax_only")
    {
        return Err("inventory schema or analysis kind is unsupported".to_owned());
    }
    if ir.get("schema").and_then(Value::as_u64) != Some(1)
        || ir.get("analysis").and_then(Value::as_str) != Some("partial_go_types_v1")
    {
        return Err("migration IR schema or analysis kind is unsupported".to_owned());
    }
    let manifest_hash = required_hash(manifest, "manifest.snapshot_hash")?;
    let inventory_hash = required_hash(inventory, "inventory.snapshot_hash")?;
    let ir_hash = required_hash(ir, "migration-ir.snapshot_hash")?;
    if manifest_hash != inventory_hash || manifest_hash != ir_hash {
        return Err(
            "manifest, inventory and migration IR refer to different source snapshots".to_owned(),
        );
    }

    let packages = ir
        .get("packages")
        .and_then(Value::as_array)
        .ok_or_else(|| "migration IR packages must be an array".to_owned())?;
    let order = ir
        .get("conversion_order")
        .and_then(Value::as_array)
        .ok_or_else(|| "migration IR conversion_order must be an array".to_owned())?;
    let mut by_import = std::collections::BTreeMap::new();
    let mut resolved = std::collections::BTreeSet::new();
    let mut blocked = std::collections::BTreeSet::new();
    let mut candidates = Vec::new();
    for package in packages {
        let import_path = package
            .get("import_path")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| "each package needs a nonempty import_path".to_owned())?;
        let status = package
            .get("status")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("package {import_path} has no status"))?;
        if !matches!(status, "resolved" | "blocked") {
            return Err(format!(
                "package {import_path} has unsupported status {status}"
            ));
        }
        for field in ["directory", "name"] {
            if package.get(field).and_then(Value::as_str).is_none() {
                return Err(format!("package {import_path} needs a string {field}"));
            }
        }
        for field in ["reasons", "diagnostics", "depends_on", "symbols"] {
            if package.get(field).and_then(Value::as_array).is_none() {
                return Err(format!("package {import_path} needs an array {field}"));
            }
        }
        if by_import.insert(import_path.to_owned(), package).is_some() {
            return Err(format!("duplicate package import_path {import_path}"));
        }
        if status == "resolved" {
            resolved.insert(import_path.to_owned());
        } else {
            blocked.insert(import_path.to_owned());
        }
    }
    let mut position = std::collections::BTreeMap::new();
    for (index, item) in order.iter().enumerate() {
        let import_path = item
            .as_str()
            .filter(|value| !value.is_empty())
            .ok_or_else(|| "conversion_order entries must be nonempty strings".to_owned())?;
        if !resolved.contains(import_path) {
            return Err(format!(
                "conversion_order contains unresolved package {import_path}"
            ));
        }
        if position.insert(import_path.to_owned(), index).is_some() {
            return Err(format!("conversion_order repeats package {import_path}"));
        }
    }
    if position.len() != resolved.len() {
        return Err("conversion_order must contain every resolved package exactly once".to_owned());
    }
    for import_path in &resolved {
        let package = by_import[import_path];
        let dependencies = package
            .get("depends_on")
            .and_then(Value::as_array)
            .ok_or_else(|| format!("package {import_path} depends_on must be an array"))?;
        for dependency in dependencies {
            let dependency = dependency
                .as_str()
                .ok_or_else(|| format!("package {import_path} has a non-string dependency"))?;
            if !by_import.contains_key(dependency) {
                return Err(format!(
                    "resolved package {import_path} references missing dependency {dependency}"
                ));
            }
            if !by_import.contains_key(dependency) {
                return Err(format!(
                    "resolved package {import_path} references missing dependency {dependency}"
                ));
            }
            if blocked.contains(dependency) {
                return Err(format!(
                    "resolved package {import_path} depends on blocked package {dependency}"
                ));
            }
            if let Some(dependency_position) = position.get(dependency) {
                if dependency_position >= &position[import_path] {
                    return Err(format!(
                        "conversion_order places {import_path} before dependency {dependency}"
                    ));
                }
            } else if resolved.contains(dependency) {
                return Err(format!("conversion_order omits dependency {dependency}"));
            }
        }
        let symbols = package
            .get("symbols")
            .and_then(Value::as_array)
            .ok_or_else(|| format!("package {import_path} symbols must be an array"))?;
        for symbol in symbols {
            if let Some(candidate) = symbol.get("rewrite_candidate") {
                for field in ["name", "source_path"] {
                    if symbol.get(field).and_then(Value::as_str).is_none() {
                        return Err(format!(
                            "rewrite candidate in {import_path} needs a string symbol {field}"
                        ));
                    }
                }
                for field in ["rule_id", "target_name", "target_source"] {
                    if candidate.get(field).and_then(Value::as_str).is_none() {
                        return Err(format!(
                            "rewrite candidate in {import_path} needs a string candidate {field}"
                        ));
                    }
                }
                candidates.push(json!({
                    "package": import_path,
                    "source_path": symbol.get("source_path"),
                    "symbol": symbol.get("name"),
                    "rule_id": candidate.get("rule_id"),
                    "target_name": candidate.get("target_name"),
                    "target_source": candidate.get("target_source"),
                }));
            }
        }
    }
    candidates.sort_by(|left, right| {
        let left_key = (
            left["package"].as_str().unwrap_or_default(),
            left["source_path"].as_str().unwrap_or_default(),
            left["symbol"].as_str().unwrap_or_default(),
        );
        let right_key = (
            right["package"].as_str().unwrap_or_default(),
            right["source_path"].as_str().unwrap_or_default(),
            right["symbol"].as_str().unwrap_or_default(),
        );
        left_key.cmp(&right_key)
    });
    let package_summaries = packages
        .iter()
        .map(|package| {
            let symbols = package["symbols"].as_array().cloned().unwrap_or_default();
            let candidate_count = symbols
                .iter()
                .filter(|symbol| symbol.get("rewrite_candidate").is_some())
                .count();
            json!({
                "import_path": package["import_path"],
                "directory": package["directory"],
                "name": package["name"],
                "status": package["status"],
                "depends_on": package["depends_on"],
                "reasons": package["reasons"],
                "symbol_count": symbols.len(),
                "rewrite_candidate_count": candidate_count,
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({
        "schema": 1,
        "status": "planned",
        "source_language": "go",
        "snapshot_hash": manifest_hash,
        "resolved_packages": resolved.len(),
        "blocked_packages": blocked.len(),
        "conversion_order": order,
        "packages": package_summaries,
        "rewrite_candidates": candidates,
        "limitations": ["partial Go type analysis", "preview candidates are not converted", "behavior equivalence is unverified"],
    }))
}

fn required_hash<'a>(value: &'a Value, label: &str) -> Result<&'a str, String> {
    value
        .get("snapshot_hash")
        .and_then(Value::as_str)
        .filter(|hash| hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or_else(|| format!("{label} must be a SHA-256 hex digest"))
}

fn write_plan_human(report: &Value, stdout: &mut impl Write) -> io::Result<()> {
    writeln!(
        stdout,
        "Go migration plan: {} resolved, {} blocked (snapshot {}).",
        report["resolved_packages"].as_u64().unwrap_or(0),
        report["blocked_packages"].as_u64().unwrap_or(0),
        report["snapshot_hash"].as_str().unwrap_or_default(),
    )?;
    for (index, package) in report["conversion_order"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        writeln!(
            stdout,
            "  {}. {}",
            index + 1,
            package.as_str().unwrap_or_default()
        )?;
    }
    for package in report["packages"].as_array().into_iter().flatten() {
        if package["status"] == "blocked" {
            let reasons = package["reasons"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(
                stdout,
                "  blocked {}: {}",
                package["import_path"].as_str().unwrap_or_default(),
                reasons
            )?;
        }
    }
    writeln!(
        stdout,
        "{} rewrite preview(s); nothing was converted and equivalence is unverified.",
        report["rewrite_candidates"].as_array().map_or(0, Vec::len),
    )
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

    fn plan_artifacts() -> (Value, Value, Value) {
        let hash = "a".repeat(64);
        let manifest = json!({
            "schema": 1,
            "source_language": "go",
            "importer": {"name": IMPORTER_NAME, "version": "0.2.0", "protocol": IMPORTER_PROTOCOL},
            "snapshot_hash": hash,
            "modules": [{"path": "go.mod", "module_path": "example.test/app", "sha256": "b".repeat(64)}],
            "license_files": []
        });
        let inventory = json!({"schema": 1, "analysis": "go_syntax_only", "snapshot_hash": hash});
        let ir = json!({
            "schema": 1,
            "analysis": "partial_go_types_v1",
            "snapshot_hash": hash,
            "packages": [
                {"import_path":"example.test/app", "directory":"", "name":"app", "status":"resolved", "reasons":[], "diagnostics":[], "depends_on":["example.test/app/predicate"], "symbols":[]},
                {"import_path":"example.test/app/predicate", "directory":"predicate", "name":"predicate", "status":"resolved", "reasons":[], "diagnostics":[], "depends_on":[], "symbols":[{"name":"IsAdult", "source_path":"predicate/predicate.go", "rewrite_candidate":{"rule_id":"GO-008", "target_name":"is_adult", "target_source":"pub fn is_adult(age: Int) -> Bool { return age >= 18 }"}}]},
                {"import_path":"example.test/app/blocked", "directory":"blocked", "name":"blocked", "status":"blocked", "reasons":["third_party_import_requires_module_resolution"], "diagnostics":[], "depends_on":[], "symbols":[]}
            ],
            "conversion_order":["example.test/app/predicate", "example.test/app"]
        });
        (manifest, inventory, ir)
    }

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

    #[test]
    fn plan_report_checks_snapshot_and_dependency_order() {
        let (manifest, inventory, ir) = plan_artifacts();
        let report = build_plan_report(&manifest, &inventory, &ir).expect("valid plan");
        assert_eq!(report["resolved_packages"], 2);
        assert_eq!(report["blocked_packages"], 1);
        assert_eq!(report["conversion_order"][0], "example.test/app/predicate");
        assert_eq!(report["rewrite_candidates"][0]["rule_id"], "GO-008");
        assert_eq!(report["packages"][2]["status"], "blocked");

        let mut stale_inventory = inventory.clone();
        stale_inventory["snapshot_hash"] = json!("c".repeat(64));
        assert!(build_plan_report(&manifest, &stale_inventory, &ir).is_err());

        let mut wrong_order = ir.clone();
        wrong_order["conversion_order"] = json!(["example.test/app", "example.test/app/predicate"]);
        assert!(build_plan_report(&manifest, &inventory, &wrong_order).is_err());

        let mut missing_edge_target = ir.clone();
        missing_edge_target["packages"][0]["depends_on"] = json!(["example.test/app/missing"]);
        assert!(build_plan_report(&manifest, &inventory, &missing_edge_target).is_err());
    }

    #[test]
    fn plan_report_rejects_symlink_artifacts_and_never_writes() {
        let root = std::env::temp_dir().join(format!("scatto-plan-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir(&root).expect("create plan directory");
        let outside = root.with_extension("outside");
        fs::write(&outside, b"{}").expect("write external artifact");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, root.join("manifest.json")).expect("create symlink");
        #[cfg(not(unix))]
        fs::write(root.join("manifest.json"), b"{}").expect("write manifest");
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        let result = plan(Some(root.to_str().unwrap()), true, &mut stdout, &mut stderr).unwrap();
        assert_eq!(result, EXIT_DIAGNOSTIC);
        assert!(stdout.is_empty());
        assert!(String::from_utf8_lossy(&stderr).contains("regular non-symlink"));
        assert_eq!(fs::read(&outside).unwrap(), b"{}");
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_file(outside);
    }
}
