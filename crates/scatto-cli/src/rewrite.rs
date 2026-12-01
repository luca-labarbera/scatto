use std::env;
use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use scatto_build::Project;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{EXIT_DIAGNOSTIC, EXIT_INTERNAL, EXIT_USAGE};

const IMPORTER_ENV: &str = "SCATTO_GO_IMPORTER";
const IMPORTER_NAME: &str = "scatto-go-importer";
const IMPORTER_PROTOCOL: u64 = 2;
const MAX_PLAN_ARTIFACT_BYTES: u64 = 128 * 1024 * 1024;
static NEXT_STAGING_ID: AtomicU64 = AtomicU64::new(0);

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

pub(super) fn report(
    migration_directory: Option<&str>,
    json_output: bool,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let Some(directory) = migration_directory else {
        writeln!(
            stderr,
            "scatto rewrite report: migration directory is required"
        )?;
        return Ok(EXIT_USAGE);
    };
    let directory = match canonical_existing_directory(directory, "migration") {
        Ok(path) => path,
        Err(message) => {
            writeln!(stderr, "scatto rewrite report: {message}")?;
            return Ok(EXIT_USAGE);
        }
    };
    let artifacts = match read_plan_artifacts(&directory) {
        Ok(artifacts) => artifacts,
        Err(message) => {
            writeln!(stderr, "scatto rewrite report: {message}")?;
            return Ok(EXIT_DIAGNOSTIC);
        }
    };
    let plan = match build_plan_report(&artifacts.0, &artifacts.1, &artifacts.2) {
        Ok(report) => report,
        Err(message) => {
            writeln!(
                stderr,
                "scatto rewrite report: migration artifacts are inconsistent: {message}"
            )?;
            return Ok(EXIT_DIAGNOSTIC);
        }
    };
    let packages = artifacts.2["packages"]
        .as_array()
        .expect("validated by plan");
    let package_reports = packages.iter().map(|package| {
        let symbols = package["symbols"].as_array().into_iter().flatten().map(|symbol| {
            let candidate = symbol.get("rewrite_candidate");
            let mut symbol_report = json!({
                "name": symbol.get("name"),
                "source_path": symbol.get("source_path"),
                "status": symbol.get("status").cloned().unwrap_or_else(|| if candidate.is_some() { json!("rewrite_candidate") } else { json!("manual") }),
                "reason": symbol.get("reason"),
            })
            ;
            if let Some(candidate) = candidate {
                symbol_report["rewrite_candidate"] = candidate.clone();
            }
            symbol_report
        }).collect::<Vec<_>>();
        json!({
            "import_path": package["import_path"], "status": package["status"],
            "reasons": package["reasons"], "depends_on": package["depends_on"],
            "symbols": symbols,
        })
    }).collect::<Vec<_>>();
    let report = json!({
        "schema": 1, "status": "reported", "source_language": "go",
        "snapshot_hash": plan["snapshot_hash"],
        "resolved_packages": plan["resolved_packages"],
        "blocked_packages": plan["blocked_packages"],
        "conversion_order": plan["conversion_order"],
        "packages": package_reports,
        "rewrite_candidates": plan["rewrite_candidates"],
        "limitations": ["partial Go type analysis", "Go source was not executed", "behavior equivalence is unverified"],
    });
    if json_output {
        writeln!(stdout, "{report}")?;
    } else {
        writeln!(
            stdout,
            "Go migration report: {} resolved, {} blocked (snapshot {}).",
            report["resolved_packages"].as_u64().unwrap_or(0),
            report["blocked_packages"].as_u64().unwrap_or(0),
            report["snapshot_hash"].as_str().unwrap_or_default()
        )?;
        for package in report["packages"].as_array().into_iter().flatten() {
            writeln!(
                stdout,
                "  {} [{}]",
                package["import_path"].as_str().unwrap_or_default(),
                package["status"].as_str().unwrap_or_default()
            )?;
            for symbol in package["symbols"].as_array().into_iter().flatten() {
                let reason = symbol["reason"]
                    .as_str()
                    .or_else(|| {
                        symbol["reason"]
                            .as_array()
                            .map(|_| "see structured reasons")
                    })
                    .unwrap_or("");
                writeln!(
                    stdout,
                    "    {} [{}]{}",
                    symbol["name"].as_str().unwrap_or_default(),
                    symbol["status"].as_str().unwrap_or("manual"),
                    if reason.is_empty() {
                        String::new()
                    } else {
                        format!(": {reason}")
                    }
                )?;
            }
        }
    }
    Ok(0)
}

pub(super) struct ConvertOptions<'a> {
    pub migration_directory: Option<&'a str>,
    pub module: Option<&'a str>,
    pub source_root: Option<&'a str>,
    pub output_directory: Option<&'a str>,
    pub mode: Option<&'a str>,
    pub json_output: bool,
}

pub(super) fn convert(
    options: ConvertOptions<'_>,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let ConvertOptions {
        migration_directory,
        module,
        source_root,
        output_directory,
        mode,
        json_output,
    } = options;
    let (
        Some(migration_directory),
        Some(module),
        Some(source_root),
        Some(output_directory),
        Some("deterministic"),
    ) = (
        migration_directory,
        module,
        source_root,
        output_directory,
        mode,
    )
    else {
        writeln!(
            stderr,
            "scatto rewrite convert: migration directory, --module, --source, --out and --mode deterministic are required"
        )?;
        return Ok(EXIT_USAGE);
    };
    let migration = match canonical_existing_directory(migration_directory, "migration") {
        Ok(path) => path,
        Err(message) => {
            writeln!(stderr, "scatto rewrite convert: {message}")?;
            return Ok(EXIT_USAGE);
        }
    };
    let source = match canonical_existing_directory(source_root, "source") {
        Ok(path) => path,
        Err(message) => {
            writeln!(stderr, "scatto rewrite convert: {message}")?;
            return Ok(EXIT_USAGE);
        }
    };
    if paths_overlap(&migration, &source) {
        writeln!(
            stderr,
            "scatto rewrite convert: migration artifacts and Go source directories must be separate"
        )?;
        return Ok(EXIT_USAGE);
    }
    let (target, parent) = match new_output_path(output_directory) {
        Ok(paths) => paths,
        Err(message) => {
            writeln!(stderr, "scatto rewrite convert: {message}")?;
            return Ok(EXIT_USAGE);
        }
    };
    if paths_overlap(&target, &source) || paths_overlap(&target, &migration) {
        writeln!(
            stderr,
            "scatto rewrite convert: output must be outside the Go source and migration directories"
        )?;
        return Ok(EXIT_USAGE);
    }
    if fs::symlink_metadata(&target).is_ok() {
        writeln!(
            stderr,
            "scatto rewrite convert: output directory already exists"
        )?;
        return Ok(EXIT_USAGE);
    }

    let artifacts = match read_plan_artifacts(&migration) {
        Ok(artifacts) => artifacts,
        Err(message) => {
            writeln!(stderr, "scatto rewrite convert: {message}")?;
            return Ok(EXIT_DIAGNOSTIC);
        }
    };
    if let Err(message) = build_plan_report(&artifacts.0, &artifacts.1, &artifacts.2) {
        writeln!(
            stderr,
            "scatto rewrite convert: migration artifacts are inconsistent: {message}"
        )?;
        return Ok(EXIT_DIAGNOSTIC);
    }
    let snapshot_hash = match required_hash(&artifacts.2, "migration-ir.snapshot_hash") {
        Ok(value) => value.to_owned(),
        Err(message) => {
            writeln!(stderr, "scatto rewrite convert: {message}")?;
            return Ok(EXIT_DIAGNOSTIC);
        }
    };
    let importer = match resolve_importer() {
        Ok(path) => path,
        Err(message) => {
            writeln!(stderr, "scatto rewrite convert: {message}")?;
            return Ok(EXIT_USAGE);
        }
    };
    if let Err(message) = check_protocol(&importer) {
        writeln!(stderr, "scatto rewrite convert: {message}")?;
        return Ok(EXIT_DIAGNOSTIC);
    }

    let (freshness, fresh_manifest, fresh_ir) =
        match verify_source_snapshot(&importer, &source, &parent) {
            Ok(snapshot) => snapshot,
            Err(message) => {
                writeln!(
                    stderr,
                    "scatto rewrite convert: cannot verify source snapshot: {message}"
                )?;
                return Ok(EXIT_DIAGNOSTIC);
            }
        };
    if freshness != snapshot_hash {
        writeln!(
            stderr,
            "scatto rewrite convert: Go source changed since scan; run `scatto rewrite scan` again"
        )?;
        return Ok(EXIT_DIAGNOSTIC);
    }
    let selected = match find_package(&fresh_ir, module) {
        Ok(package) => package,
        Err(message) => {
            writeln!(
                stderr,
                "scatto rewrite convert: freshly scanned source: {message}"
            )?;
            return Ok(EXIT_DIAGNOSTIC);
        }
    };
    let candidates = match collect_deterministic_candidates(selected) {
        Ok(candidates) if !candidates.is_empty() => candidates,
        Ok(_) => {
            writeln!(
                stderr,
                "scatto rewrite convert: freshly scanned module has no supported deterministic candidates"
            )?;
            return Ok(EXIT_DIAGNOSTIC);
        }
        Err(message) => {
            writeln!(stderr, "scatto rewrite convert: {message}")?;
            return Ok(EXIT_DIAGNOSTIC);
        }
    };
    let skipped_symbols = match collect_skipped_symbols(selected) {
        Ok(symbols) => symbols,
        Err(message) => {
            writeln!(stderr, "scatto rewrite convert: {message}")?;
            return Ok(EXIT_DIAGNOSTIC);
        }
    };

    let staging = match TemporaryDirectory::create(&parent, "scatto-convert") {
        Ok(directory) => directory,
        Err(error) => {
            writeln!(
                stderr,
                "scatto rewrite convert: cannot create staging directory: {error}"
            )?;
            return Ok(EXIT_INTERNAL);
        }
    };
    let report = match build_converted_library(
        &staging.path,
        &source,
        &fresh_manifest,
        module,
        &snapshot_hash,
        &candidates,
        &skipped_symbols,
    ) {
        Ok(report) => report,
        Err(message) => {
            writeln!(
                stderr,
                "scatto rewrite convert: generated Scatto library failed checking: {message}"
            )?;
            return Ok(EXIT_DIAGNOSTIC);
        }
    };
    if fs::symlink_metadata(&target).is_ok() {
        writeln!(
            stderr,
            "scatto rewrite convert: output appeared during conversion; refusing to replace it"
        )?;
        return Ok(EXIT_USAGE);
    }
    if let Err(error) = fs::rename(&staging.path, &target) {
        writeln!(
            stderr,
            "scatto rewrite convert: cannot publish checked staging directory: {error}"
        )?;
        return Ok(EXIT_INTERNAL);
    }
    std::mem::forget(staging);
    let report_path = target.join("migration-report.json");
    if json_output {
        writeln!(stdout, "{report}")?;
    } else {
        writeln!(
            stdout,
            "Wrote {} type-checked deterministic candidate(s) to {}; {} other symbol(s) remain manual or blocked. Equivalence is unverified.",
            candidates.len(),
            target.display(),
            skipped_symbols.len()
        )?;
        writeln!(stdout, "Report: {}", report_path.display())?;
    }
    Ok(0)
}

#[derive(Debug)]
struct RewriteCandidate {
    source_path: String,
    source_start: u64,
    source_end: u64,
    symbol: String,
    rule_id: String,
    target_name: String,
    target_source: String,
}

fn canonical_existing_directory(path: &str, label: &str) -> Result<PathBuf, String> {
    let requested = PathBuf::from(path);
    let metadata = fs::symlink_metadata(&requested)
        .map_err(|error| format!("{label} directory cannot be inspected: {error}"))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(format!("{label} path must be a non-symlink directory"));
    }
    fs::canonicalize(requested)
        .map_err(|error| format!("cannot resolve {label} directory: {error}"))
}

fn new_output_path(path: &str) -> Result<(PathBuf, PathBuf), String> {
    let requested = PathBuf::from(path);
    let name = requested
        .file_name()
        .ok_or_else(|| "output path must name a new directory".to_owned())?;
    let parent = requested
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent_metadata = fs::symlink_metadata(parent)
        .map_err(|error| format!("output parent cannot be inspected: {error}"))?;
    if parent_metadata.file_type().is_symlink() || !parent_metadata.is_dir() {
        return Err("output parent must be an existing non-symlink directory".to_owned());
    }
    let parent = fs::canonicalize(parent)
        .map_err(|error| format!("cannot resolve output parent: {error}"))?;
    Ok((parent.join(name), parent))
}

fn paths_overlap(left: &Path, right: &Path) -> bool {
    left.starts_with(right) || right.starts_with(left)
}

fn find_package<'a>(ir: &'a Value, import_path: &str) -> Result<&'a Value, String> {
    let packages = ir
        .get("packages")
        .and_then(Value::as_array)
        .ok_or_else(|| "migration IR packages must be an array".to_owned())?;
    let mut matches = packages
        .iter()
        .filter(|package| package.get("import_path").and_then(Value::as_str) == Some(import_path));
    let Some(package) = matches.next() else {
        return Err(format!(
            "module {import_path} is not present in the migration IR"
        ));
    };
    if matches.next().is_some() {
        return Err(format!(
            "module {import_path} is ambiguous in the migration IR"
        ));
    }
    if package.get("status").and_then(Value::as_str) != Some("resolved") {
        return Err(format!(
            "module {import_path} is blocked and cannot be converted"
        ));
    }
    Ok(package)
}

fn collect_deterministic_candidates(package: &Value) -> Result<Vec<RewriteCandidate>, String> {
    let import_path = package
        .get("import_path")
        .and_then(Value::as_str)
        .unwrap_or("<unknown module>");
    let symbols = package
        .get("symbols")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("module {import_path} symbols must be an array"))?;
    let mut candidates = Vec::new();
    for symbol in symbols {
        let Some(candidate) = symbol.get("rewrite_candidate") else {
            continue;
        };
        let string = |object: &Value, field: &str| {
            object
                .get(field)
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| format!("module {import_path} has a candidate with invalid {field}"))
        };
        let rule_id = string(candidate, "rule_id")?;
        if !matches!(rule_id.as_str(), "GO-008" | "GO-009" | "GO-010") {
            return Err(format!(
                "module {import_path} contains unsupported deterministic rule {rule_id}"
            ));
        }
        let source_start = symbol
            .get("start_byte")
            .and_then(Value::as_u64)
            .ok_or_else(|| "candidate has invalid start_byte".to_owned())?;
        let source_end = symbol
            .get("end_byte")
            .and_then(Value::as_u64)
            .ok_or_else(|| "candidate has invalid end_byte".to_owned())?;
        if source_end < source_start {
            return Err("candidate has a reversed source range".to_owned());
        }
        candidates.push(RewriteCandidate {
            source_path: string(symbol, "source_path")?,
            source_start,
            source_end,
            symbol: string(symbol, "name")?,
            rule_id,
            target_name: string(candidate, "target_name")?,
            target_source: string(candidate, "target_source")?,
        });
    }
    candidates.sort_by(|left, right| {
        (&left.source_path, left.source_start, &left.symbol).cmp(&(
            &right.source_path,
            right.source_start,
            &right.symbol,
        ))
    });
    Ok(candidates)
}

fn collect_skipped_symbols(package: &Value) -> Result<Vec<Value>, String> {
    let import_path = package
        .get("import_path")
        .and_then(Value::as_str)
        .unwrap_or("<unknown module>");
    let symbols = package
        .get("symbols")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("module {import_path} symbols must be an array"))?;
    let mut skipped = Vec::new();
    for symbol in symbols {
        if symbol.get("rewrite_candidate").is_some() {
            continue;
        }
        skipped.push(json!({
            "source_path": symbol.get("source_path"),
            "symbol": symbol.get("name"),
            "status": symbol.get("status"),
            "reason": symbol.get("reason"),
        }));
    }
    skipped.sort_by(|left, right| {
        let left_key = (
            left["source_path"].as_str().unwrap_or_default(),
            left["symbol"].as_str().unwrap_or_default(),
        );
        let right_key = (
            right["source_path"].as_str().unwrap_or_default(),
            right["symbol"].as_str().unwrap_or_default(),
        );
        left_key.cmp(&right_key)
    });
    Ok(skipped)
}

fn verify_source_snapshot(
    importer: &Path,
    source: &Path,
    parent: &Path,
) -> Result<(String, Value, Value), String> {
    let temporary = TemporaryDirectory::create(parent, "scatto-snapshot")
        .map_err(|error| format!("cannot create snapshot staging directory: {error}"))?;
    let output = temporary.path.join("scan");
    let mut command = Command::new(importer);
    command
        .env_clear()
        .env("GOPROXY", "off")
        .env("GOSUMDB", "off");
    if let Some(cache) = env::var_os("GOCACHE") {
        command.env("GOCACHE", cache);
    }
    let child = command
        .arg("scan")
        .arg("--root")
        .arg(source)
        .arg("--out")
        .arg(&output)
        .output()
        .map_err(|error| format!("cannot launch Go importer: {error}"))?;
    if !child.status.success() {
        return Err(String::from_utf8_lossy(&child.stderr).trim().to_owned());
    }
    let summary = parse_summary(&child)?;
    let artifacts = read_plan_artifacts(&output)?;
    let report = build_plan_report(&artifacts.0, &artifacts.1, &artifacts.2)
        .map_err(|error| format!("fresh Go scan returned inconsistent artifacts: {error}"))?;
    if report["snapshot_hash"].as_str() != Some(summary.snapshot_hash.as_str()) {
        return Err("fresh Go scan summary does not match its artifacts".to_owned());
    }
    Ok((summary.snapshot_hash, artifacts.0, artifacts.2))
}

fn copy_license_files(
    source_root: &Path,
    staging: &Path,
    manifest: &Value,
) -> Result<Vec<String>, String> {
    let records = manifest
        .get("license_files")
        .and_then(Value::as_array)
        .ok_or_else(|| "source manifest license_files must be an array".to_owned())?;
    let mut copied = Vec::new();
    for record in records {
        let relative = record
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| "license record needs a relative path".to_owned())?;
        let expected_hash = record
            .get("sha256")
            .and_then(Value::as_str)
            .filter(|hash| hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .ok_or_else(|| format!("license record {relative} has an invalid SHA-256"))?;
        let relative_path = Path::new(relative);
        if relative.contains('\\')
            || relative_path.as_os_str().is_empty()
            || relative_path
                .components()
                .any(|component| !matches!(component, Component::Normal(_)))
        {
            return Err(format!(
                "license path {relative:?} is not a normalized relative path"
            ));
        }
        let mut source_path = source_root.to_path_buf();
        let components = relative_path.components().collect::<Vec<_>>();
        for (index, component) in components.iter().enumerate() {
            source_path.push(component.as_os_str());
            let metadata = fs::symlink_metadata(&source_path)
                .map_err(|error| format!("cannot inspect source license {relative}: {error}"))?;
            if metadata.file_type().is_symlink() {
                return Err(format!("refusing symlinked license path {relative}"));
            }
            if index + 1 == components.len() {
                if !metadata.is_file() || metadata.len() > 16 * 1024 * 1024 {
                    return Err(format!("license {relative} is not a bounded regular file"));
                }
            } else if !metadata.is_dir() {
                return Err(format!(
                    "license path {relative} has a non-directory component"
                ));
            }
        }
        let bytes = fs::read(&source_path)
            .map_err(|error| format!("cannot read source license {relative}: {error}"))?;
        let actual_hash = format!("{:x}", Sha256::digest(&bytes));
        if actual_hash != expected_hash {
            return Err(format!("source license {relative} changed after scan"));
        }
        let target_path = staging.join(relative_path);
        if let Some(parent) = target_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create license output directory: {error}"))?;
        }
        fs::write(&target_path, bytes)
            .map_err(|error| format!("cannot copy license {relative}: {error}"))?;
        copied.push(relative.to_owned());
    }
    copied.sort();
    Ok(copied)
}

fn build_converted_library(
    staging: &Path,
    source_root: &Path,
    source_manifest: &Value,
    module: &str,
    snapshot_hash: &str,
    candidates: &[RewriteCandidate],
    skipped_symbols: &[Value],
) -> Result<Value, String> {
    let package_name = "go_migration";
    let manifest = format!(
        "[package]\nname = \"{package_name}\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"lib\"\n"
    );
    fs::write(staging.join("scatto.toml"), manifest).map_err(|error| error.to_string())?;
    let copied_license_files = copy_license_files(source_root, staging, source_manifest)?;
    fs::create_dir(staging.join("src")).map_err(|error| error.to_string())?;
    let mut source = candidates
        .iter()
        .map(|candidate| candidate.target_source.trim().to_owned())
        .collect::<Vec<_>>()
        .join("\n\n");
    source.push('\n');
    fs::write(staging.join("src/converted.sctt"), source).map_err(|error| error.to_string())?;
    let project = Project::open(staging).map_err(|error| error.to_string())?;
    let checked = project.check().map_err(|error| error.to_string())?;
    if !checked.success() {
        return Err(checked.report().render_human());
    }
    let converted = candidates
        .iter()
        .map(|candidate| {
            json!({
                "source_path": candidate.source_path,
                "start_byte": candidate.source_start,
                "end_byte": candidate.source_end,
                "symbol": candidate.symbol,
                "rule_id": candidate.rule_id,
                "target_path": "src/converted.sctt",
                "target_name": candidate.target_name,
                "status": "type_checked_equivalence_unverified",
            })
        })
        .collect::<Vec<_>>();
    let report = json!({
        "schema": 1,
        "status": "converted_candidate",
        "source_language": "go",
        "source_module": module,
        "snapshot_hash": snapshot_hash,
        "mode": "deterministic",
        "target_package": package_name,
        "type_checked": true,
        "equivalence": "unverified",
        "source_modified": false,
        "copied_license_files": copied_license_files,
        "converted_symbols": converted,
        "skipped_symbols": skipped_symbols,
        "limitations": ["only exact deterministic GO-008, GO-009 and GO-010 candidates converted", "Go source was not executed", "behavior equivalence was not tested"],
    });
    fs::write(
        staging.join("migration-report.json"),
        serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())?;
    Ok(report)
}

struct TemporaryDirectory {
    path: PathBuf,
}

impl TemporaryDirectory {
    fn create(parent: &Path, label: &str) -> io::Result<Self> {
        for _ in 0..32 {
            let id = NEXT_STAGING_ID.fetch_add(1, Ordering::Relaxed);
            let path = parent.join(format!(".{label}-{}-{id}.tmp", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self { path }),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "cannot allocate staging directory",
        ))
    }
}

impl Drop for TemporaryDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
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
    fn deterministic_converter_accepts_go008_go009_and_go010_candidates() {
        let package = json!({
            "import_path": "example.test/app",
            "symbols": [
                {"name":"A", "source_path":"a.go", "start_byte":0, "end_byte":1, "rewrite_candidate":{"rule_id":"GO-008", "target_name":"a", "target_source":"pub fn a() -> Bool { return true }"}},
                {"name":"B", "source_path":"b.go", "start_byte":0, "end_byte":1, "rewrite_candidate":{"rule_id":"GO-009", "target_name":"b", "target_source":"pub fn b(value: Bool) -> Bool { return value }"}},
                {"name":"C", "source_path":"c.go", "start_byte":0, "end_byte":1, "rewrite_candidate":{"rule_id":"GO-010", "target_name":"c", "target_source":"pub fn c(left: Int, right: Int) -> Bool { return left < right }"}}
            ]
        });
        let candidates = collect_deterministic_candidates(&package).expect("supported rules");
        assert_eq!(
            candidates
                .iter()
                .map(|candidate| candidate.rule_id.as_str())
                .collect::<Vec<_>>(),
            ["GO-008", "GO-009", "GO-010"]
        );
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

    #[test]
    fn go008_conversion_writes_a_new_type_checked_library_and_unverified_report() {
        let parent =
            std::env::temp_dir().join(format!("scatto-convert-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&parent);
        fs::create_dir(&parent).expect("create temp parent");
        let stage = parent.join("stage");
        fs::create_dir(&stage).expect("create staging project");
        let source_root = parent.join("go-source");
        fs::create_dir(&source_root).expect("create source root");
        fs::write(source_root.join("LICENSE"), b"MIT\n").expect("write source license");
        let source_manifest = json!({
            "license_files":[{"path":"LICENSE", "sha256":format!("{:x}", Sha256::digest(b"MIT\n"))}]
        });
        let candidate = RewriteCandidate {
            source_path: "adult.go".to_owned(),
            source_start: 10,
            source_end: 50,
            symbol: "IsAdult".to_owned(),
            rule_id: "GO-008".to_owned(),
            target_name: "is_adult".to_owned(),
            target_source: "pub fn is_adult(age: Int) -> Bool {\n    return age >= 18\n}"
                .to_owned(),
        };
        let report = build_converted_library(
            &stage,
            &source_root,
            &source_manifest,
            "example.test/app",
            &"a".repeat(64),
            &[candidate],
            &[json!({"source_path":"adult.go", "symbol":"Add", "status":"manual", "reason":"overflow-sensitive arithmetic"})],
        )
        .expect("generated Scatto project should type-check");
        assert_eq!(report["type_checked"], true);
        assert_eq!(report["equivalence"], "unverified");
        assert_eq!(report["source_modified"], false);
        assert_eq!(report["copied_license_files"][0], "LICENSE");
        assert_eq!(report["skipped_symbols"][0]["symbol"], "Add");
        assert_eq!(fs::read(stage.join("LICENSE")).unwrap(), b"MIT\n");
        assert!(stage.join("src/converted.sctt").is_file());
        assert!(stage.join("migration-report.json").is_file());

        let traversal_manifest = json!({
            "license_files":[{"path":"../outside/LICENSE", "sha256":format!("{:x}", Sha256::digest(b"MIT\n"))}]
        });
        assert!(copy_license_files(&source_root, &stage, &traversal_manifest).is_err());

        let tampered_manifest = json!({
            "license_files":[{"path":"LICENSE", "sha256":"0".repeat(32)}]
        });
        assert!(copy_license_files(&source_root, &stage, &tampered_manifest).is_err());
        let _ = fs::remove_dir_all(parent);
    }
}
