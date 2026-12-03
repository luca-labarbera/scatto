use std::env;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use scatto_build::Project;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{EXIT_DIAGNOSTIC, EXIT_INTERNAL, EXIT_USAGE, configured_runtime_archive};

const IMPORTER_ENV: &str = "SCATTO_GO_IMPORTER";
const IMPORTER_NAME: &str = "scatto-go-importer";
const IMPORTER_PROTOCOL: u64 = 2;
const MAX_PLAN_ARTIFACT_BYTES: u64 = 128 * 1024 * 1024;
const MAX_VERIFY_CANDIDATES: usize = 64;
const MAX_VERIFY_SOURCE_BYTES: u64 = 1024 * 1024;
const MAX_CUSTOM_FIXTURE_FILE_BYTES: u64 = 1024 * 1024;
const MAX_CUSTOM_FIXTURE_CASES: usize = 512;
const MAX_CUSTOM_FIXTURES_PER_SYMBOL: usize = 256;
const MAX_CUSTOM_FIXTURE_ID_BYTES: usize = 48;
const MAX_VERIFY_OUTPUT_BYTES: usize = 256 * 1024;
const MAX_VERIFY_ERROR_BYTES: usize = 8 * 1024;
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

    let (freshness, fresh_manifest, _fresh_inventory, fresh_ir) =
        match verify_source_snapshot(&importer, &source, &parent, None) {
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

pub(super) struct VerifyOptions<'a> {
    pub migration_directory: Option<&'a str>,
    pub module: Option<&'a str>,
    pub source_root: Option<&'a str>,
    pub converted_directory: Option<&'a str>,
    pub fixtures_file: Option<&'a str>,
    pub approve_execution: bool,
    pub offline: bool,
    pub json_output: bool,
}

pub(super) fn verify(
    options: VerifyOptions<'_>,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let VerifyOptions {
        migration_directory,
        module,
        source_root,
        converted_directory,
        fixtures_file,
        approve_execution,
        offline,
        json_output,
    } = options;
    let (Some(migration_directory), Some(module), Some(source_root), Some(converted_directory)) = (
        migration_directory,
        module,
        source_root,
        converted_directory,
    ) else {
        writeln!(
            stderr,
            "scatto rewrite verify: migration directory, --module, --source and --converted are required"
        )?;
        return Ok(EXIT_USAGE);
    };
    if !approve_execution {
        writeln!(
            stderr,
            "scatto rewrite verify: add --approve-execution to run isolated generated candidate fixtures"
        )?;
        return Ok(EXIT_USAGE);
    }
    if !offline {
        writeln!(
            stderr,
            "scatto rewrite verify: --offline is required; the verifier never resolves packages from the network"
        )?;
        return Ok(EXIT_USAGE);
    }

    let migration = match canonical_existing_directory(migration_directory, "migration") {
        Ok(path) => path,
        Err(message) => {
            writeln!(stderr, "scatto rewrite verify: {message}")?;
            return Ok(EXIT_USAGE);
        }
    };
    let source = match canonical_existing_directory(source_root, "source") {
        Ok(path) => path,
        Err(message) => {
            writeln!(stderr, "scatto rewrite verify: {message}")?;
            return Ok(EXIT_USAGE);
        }
    };
    let converted = match canonical_existing_directory(converted_directory, "converted library") {
        Ok(path) => path,
        Err(message) => {
            writeln!(stderr, "scatto rewrite verify: {message}")?;
            return Ok(EXIT_USAGE);
        }
    };
    if paths_overlap(&migration, &source)
        || paths_overlap(&converted, &source)
        || paths_overlap(&converted, &migration)
    {
        writeln!(
            stderr,
            "scatto rewrite verify: migration, source and converted directories must not overlap"
        )?;
        return Ok(EXIT_USAGE);
    }
    let Some(parent) = converted.parent() else {
        writeln!(
            stderr,
            "scatto rewrite verify: converted library has no parent directory"
        )?;
        return Ok(EXIT_USAGE);
    };

    let artifacts = match read_plan_artifacts(&migration) {
        Ok(artifacts) => artifacts,
        Err(message) => {
            writeln!(stderr, "scatto rewrite verify: {message}")?;
            return Ok(EXIT_DIAGNOSTIC);
        }
    };
    if let Err(message) = build_plan_report(&artifacts.0, &artifacts.1, &artifacts.2) {
        writeln!(
            stderr,
            "scatto rewrite verify: migration artifacts are inconsistent: {message}"
        )?;
        return Ok(EXIT_DIAGNOSTIC);
    }
    let expected_snapshot = match required_hash(&artifacts.2, "migration-ir.snapshot_hash") {
        Ok(hash) => hash.to_owned(),
        Err(message) => {
            writeln!(stderr, "scatto rewrite verify: {message}")?;
            return Ok(EXIT_DIAGNOSTIC);
        }
    };
    let importer = match resolve_importer() {
        Ok(path) => path,
        Err(message) => {
            writeln!(stderr, "scatto rewrite verify: {message}")?;
            return Ok(EXIT_USAGE);
        }
    };
    if let Err(message) = check_protocol(&importer) {
        writeln!(stderr, "scatto rewrite verify: {message}")?;
        return Ok(EXIT_DIAGNOSTIC);
    }

    let temporary = match TemporaryDirectory::create(parent, "scatto-verify") {
        Ok(directory) => directory,
        Err(error) => {
            writeln!(
                stderr,
                "scatto rewrite verify: cannot create fixture directory: {error}"
            )?;
            return Ok(EXIT_INTERNAL);
        }
    };
    let go_cache = temporary.path.join("go-cache");
    if let Err(error) = fs::create_dir_all(&go_cache) {
        writeln!(
            stderr,
            "scatto rewrite verify: cannot create isolated Go cache: {error}"
        )?;
        return Ok(EXIT_INTERNAL);
    }
    let (freshness, _fresh_manifest, fresh_inventory, fresh_ir) =
        match verify_source_snapshot(&importer, &source, parent, Some(&go_cache)) {
            Ok(snapshot) => snapshot,
            Err(message) => {
                writeln!(
                    stderr,
                    "scatto rewrite verify: cannot refresh source snapshot: {message}"
                )?;
                return Ok(EXIT_DIAGNOSTIC);
            }
        };
    if freshness != expected_snapshot {
        writeln!(
            stderr,
            "scatto rewrite verify: Go source changed since scan; run `scatto rewrite scan` and `convert` again"
        )?;
        return Ok(EXIT_DIAGNOSTIC);
    }
    let selected = match find_package(&fresh_ir, module) {
        Ok(package) => package,
        Err(message) => {
            writeln!(
                stderr,
                "scatto rewrite verify: freshly scanned source: {message}"
            )?;
            return Ok(EXIT_DIAGNOSTIC);
        }
    };
    let candidates = match collect_deterministic_candidates(selected) {
        Ok(candidates) if !candidates.is_empty() => candidates,
        Ok(_) => {
            writeln!(
                stderr,
                "scatto rewrite verify: selected module has no supported deterministic candidates"
            )?;
            return Ok(EXIT_DIAGNOSTIC);
        }
        Err(message) => {
            writeln!(stderr, "scatto rewrite verify: {message}")?;
            return Ok(EXIT_DIAGNOSTIC);
        }
    };
    if candidates.len() > MAX_VERIFY_CANDIDATES {
        writeln!(
            stderr,
            "scatto rewrite verify: module exceeds the {MAX_VERIFY_CANDIDATES}-candidate fixture limit"
        )?;
        return Ok(EXIT_DIAGNOSTIC);
    }

    let conversion_report = match read_json_file(
        &converted.join("migration-report.json"),
        "conversion report",
    ) {
        Ok(report) => report,
        Err(message) => {
            writeln!(stderr, "scatto rewrite verify: {message}")?;
            return Ok(EXIT_DIAGNOSTIC);
        }
    };
    if let Err(message) =
        validate_conversion_for_verify(&conversion_report, module, &expected_snapshot, &candidates)
    {
        writeln!(stderr, "scatto rewrite verify: {message}")?;
        return Ok(EXIT_DIAGNOSTIC);
    }
    let converted_src_directory = converted.join("src");
    match fs::symlink_metadata(&converted_src_directory) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            writeln!(
                stderr,
                "scatto rewrite verify: converted src must be a non-symlink directory"
            )?;
            return Ok(EXIT_DIAGNOSTIC);
        }
        Err(error) => {
            writeln!(
                stderr,
                "scatto rewrite verify: cannot inspect converted src directory: {error}"
            )?;
            return Ok(EXIT_DIAGNOSTIC);
        }
        _ => {}
    }
    let converted_source = match read_regular_file(
        &converted.join("src/converted.sctt"),
        MAX_VERIFY_SOURCE_BYTES,
        "converted Scatto source",
    ) {
        Ok(source) => source,
        Err(message) => {
            writeln!(stderr, "scatto rewrite verify: {message}")?;
            return Ok(EXIT_DIAGNOSTIC);
        }
    };
    let (expected_target, _) = match converted_target_source_and_ranges(&candidates) {
        Ok(source) => source,
        Err(message) => {
            writeln!(stderr, "scatto rewrite verify: {message}")?;
            return Ok(EXIT_DIAGNOSTIC);
        }
    };
    if converted_source != expected_target.as_bytes() {
        writeln!(
            stderr,
            "scatto rewrite verify: converted source differs from the checked migration candidates"
        )?;
        return Ok(EXIT_DIAGNOSTIC);
    }
    let mut prepared =
        match prepare_verify_candidates(&source, selected, &fresh_inventory, candidates) {
            Ok(candidates) => candidates,
            Err(message) => {
                writeln!(stderr, "scatto rewrite verify: {message}")?;
                return Ok(EXIT_DIAGNOSTIC);
            }
        };
    if let Some(fixtures_file) = fixtures_file {
        match append_custom_fixtures(fixtures_file, &mut prepared) {
            Ok(_) => {}
            Err(message) => {
                writeln!(
                    stderr,
                    "scatto rewrite verify: invalid custom fixtures: {message}"
                )?;
                return Ok(EXIT_USAGE);
            }
        }
    }
    let fixture_count = prepared
        .iter()
        .map(|candidate| candidate.fixtures.len())
        .sum::<usize>();
    if fixture_count == 0 || fixture_count > 2_048 {
        writeln!(
            stderr,
            "scatto rewrite verify: generated fixture count is outside the supported bound"
        )?;
        return Ok(EXIT_DIAGNOSTIC);
    }

    let go_directory = temporary.path.join("go-fixture");
    let target_directory = temporary.path.join("scatto-fixture");
    for directory in [&go_directory, &target_directory] {
        if let Err(error) = fs::create_dir_all(directory) {
            writeln!(
                stderr,
                "scatto rewrite verify: cannot create generated fixture project: {error}"
            )?;
            return Ok(EXIT_INTERNAL);
        }
    }
    if let Err(error) = fs::create_dir_all(target_directory.join("src")) {
        writeln!(
            stderr,
            "scatto rewrite verify: cannot create Scatto fixture source directory: {error}"
        )?;
        return Ok(EXIT_INTERNAL);
    }
    let go_source = match render_go_fixture_source(&prepared) {
        Ok(source) => source,
        Err(message) => {
            writeln!(stderr, "scatto rewrite verify: {message}")?;
            return Ok(EXIT_DIAGNOSTIC);
        }
    };
    let scatto_source = match render_scatto_fixture_source(&prepared) {
        Ok(source) => source,
        Err(message) => {
            writeln!(stderr, "scatto rewrite verify: {message}")?;
            return Ok(EXIT_DIAGNOSTIC);
        }
    };
    if go_source.len() > MAX_VERIFY_SOURCE_BYTES as usize
        || scatto_source.len() > MAX_VERIFY_SOURCE_BYTES as usize
    {
        writeln!(
            stderr,
            "scatto rewrite verify: generated fixture source exceeds the 1 MiB limit"
        )?;
        return Ok(EXIT_DIAGNOSTIC);
    }
    if let Err(error) = fs::write(go_directory.join("main.go"), go_source) {
        writeln!(
            stderr,
            "scatto rewrite verify: cannot write Go fixture source: {error}"
        )?;
        return Ok(EXIT_INTERNAL);
    }
    let scatto_manifest = "[package]\nname = \"rewrite_verify\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n";
    if let Err(error) = fs::write(target_directory.join("scatto.toml"), scatto_manifest)
        .and_then(|()| fs::write(target_directory.join("src/main.sctt"), scatto_source))
    {
        writeln!(
            stderr,
            "scatto rewrite verify: cannot write Scatto fixture project: {error}"
        )?;
        return Ok(EXIT_INTERNAL);
    }

    let runtime_archive = match configured_runtime_archive() {
        Ok(path) => path,
        Err(message) => {
            writeln!(
                stderr,
                "scatto rewrite verify: cannot resolve Scatto runtime archive: {message}"
            )?;
            return Ok(EXIT_USAGE);
        }
    };
    let scatto_executable = match env::current_exe() {
        Ok(path) => path,
        Err(error) => {
            writeln!(
                stderr,
                "scatto rewrite verify: cannot locate the Scatto executable: {error}"
            )?;
            return Ok(EXIT_INTERNAL);
        }
    };
    let execution = run_verify_fixtures(
        &go_directory,
        &target_directory,
        &temporary.path,
        &go_cache,
        &runtime_archive,
        &scatto_executable,
    );
    let (report, stage_failure) = match execution {
        Ok((source_output, target_output)) => {
            match build_verification_report(
                module,
                &expected_snapshot,
                &prepared,
                &source_output,
                &target_output,
            ) {
                Ok(report) => (report, None),
                Err(message) => {
                    let failure = Box::new(VerifyFailure {
                        status: "invalid_fixture_output",
                        stage: "fixture_output",
                        message,
                        stages: VerifyStages::passed(),
                    });
                    let report = build_verification_failure_report(
                        module,
                        &expected_snapshot,
                        &prepared,
                        fixture_count,
                        &failure,
                    );
                    (report, Some(failure))
                }
            }
        }
        Err(failure) => (
            build_verification_failure_report(
                module,
                &expected_snapshot,
                &prepared,
                fixture_count,
                &failure,
            ),
            Some(failure),
        ),
    };
    let passed = report["status"] == "fixture_passed";
    if json_output {
        writeln!(stdout, "{report}")?;
        if let Some(failure) = &stage_failure {
            writeln!(
                stderr,
                "scatto rewrite verify: {}: {}",
                failure.stage, failure.message
            )?;
        }
    } else {
        if let Some(failure) = &stage_failure {
            writeln!(
                stderr,
                "scatto rewrite verify: {}: {}",
                failure.stage, failure.message
            )?;
        } else {
            writeln!(
                stdout,
                "Go migration verification: {} fixture(s), {} candidate(s), status {}.",
                fixture_count,
                prepared.len(),
                report["status"].as_str().unwrap_or("unknown")
            )?;
            writeln!(
                stdout,
                "Finite fixtures are evidence for the tested inputs, not a proof of universal equivalence."
            )?;
        }
        if !passed && stage_failure.is_none() {
            for symbol in report["symbols"].as_array().into_iter().flatten() {
                for case in symbol["cases"].as_array().into_iter().flatten() {
                    if case["matched"] == false {
                        let expected = case
                            .get("expected_result")
                            .and_then(Value::as_bool)
                            .map(|value| value.to_string())
                            .unwrap_or_else(|| "unspecified".to_owned());
                        writeln!(
                            stderr,
                            "  {} {} on {:?}: Go={}, Scatto={}, expected={}",
                            symbol["rule_id"].as_str().unwrap_or("unknown rule"),
                            symbol["symbol"].as_str().unwrap_or("unknown symbol"),
                            case["inputs"],
                            case["source_result"],
                            case["target_result"],
                            expected
                        )?;
                    }
                }
            }
        }
    }
    Ok(if passed { 0 } else { EXIT_DIAGNOSTIC })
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
    error: Option<GoErrorMetadata>,
}

#[derive(Debug, Clone)]
struct GoErrorMetadata {
    error_type: String,
    sentinel_name: String,
    sentinel_tag: String,
    sentinel_message: String,
    operator: String,
    threshold: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TargetByteRange {
    start: u64,
    end: u64,
}

#[derive(Debug)]
struct VerifyParameter {
    name: String,
    ty: String,
}

#[derive(Debug, Clone)]
struct VerifyFixture {
    id: String,
    inputs: Vec<String>,
    kind: &'static str,
    expected_result: Option<FixtureResult>,
}

#[derive(Debug, Clone, PartialEq)]
enum FixtureResult {
    Bool(bool),
    Int(i64),
    ErrorOk(i64),
    ErrorSentinel {
        tag: String,
        message: String,
        message_matches: bool,
    },
}

impl FixtureResult {
    fn to_json(&self) -> Value {
        match self {
            Self::Bool(value) => json!(value),
            Self::Int(value) => json!(value),
            Self::ErrorOk(value) => json!({"kind": "ok", "value": value}),
            Self::ErrorSentinel {
                tag,
                message,
                message_matches,
            } => {
                json!({"kind": "error", "tag": tag, "message": message, "message_matches": message_matches})
            }
        }
    }
}

#[derive(Debug)]
struct PreparedVerifyCandidate {
    candidate: RewriteCandidate,
    original_function: String,
    fixtures: Vec<VerifyFixture>,
}

fn validate_conversion_for_verify(
    report: &Value,
    module: &str,
    snapshot_hash: &str,
    candidates: &[RewriteCandidate],
) -> Result<(), String> {
    if report.get("schema").and_then(Value::as_u64) != Some(2)
        || report.get("status").and_then(Value::as_str) != Some("converted_candidate")
        || report.get("source_language").and_then(Value::as_str) != Some("go")
        || report.get("source_module").and_then(Value::as_str) != Some(module)
        || report.get("snapshot_hash").and_then(Value::as_str) != Some(snapshot_hash)
        || report.get("type_checked").and_then(Value::as_bool) != Some(true)
        || report.get("source_modified").and_then(Value::as_bool) != Some(false)
        || report.get("equivalence").and_then(Value::as_str) != Some("unverified")
    {
        return Err(
            "conversion report does not match the checked module and source snapshot".to_owned(),
        );
    }
    let converted = report
        .get("converted_symbols")
        .and_then(Value::as_array)
        .ok_or_else(|| "conversion report converted_symbols must be an array".to_owned())?;
    if converted.len() != candidates.len() {
        return Err(
            "conversion report candidate count differs from the fresh source scan".to_owned(),
        );
    }
    let (_, target_ranges) = converted_target_source_and_ranges(candidates)?;
    for ((record, candidate), target_range) in converted.iter().zip(candidates).zip(target_ranges) {
        if record.get("source_path").and_then(Value::as_str) != Some(candidate.source_path.as_str())
            || record.get("symbol").and_then(Value::as_str) != Some(candidate.symbol.as_str())
            || record.get("rule_id").and_then(Value::as_str) != Some(candidate.rule_id.as_str())
            || record.get("target_path").and_then(Value::as_str) != Some("src/converted.sctt")
            || record.get("target_name").and_then(Value::as_str)
                != Some(candidate.target_name.as_str())
            || record.get("start_byte").and_then(Value::as_u64) != Some(candidate.source_start)
            || record.get("end_byte").and_then(Value::as_u64) != Some(candidate.source_end)
            || record.get("target_start_byte").and_then(Value::as_u64) != Some(target_range.start)
            || record.get("target_end_byte").and_then(Value::as_u64) != Some(target_range.end)
            || record.get("status").and_then(Value::as_str)
                != Some("type_checked_equivalence_unverified")
        {
            return Err(format!(
                "conversion report entry for {} does not match the fresh source scan and generated source map",
                candidate.symbol
            ));
        }
    }
    Ok(())
}

fn converted_target_source_and_ranges(
    candidates: &[RewriteCandidate],
) -> Result<(String, Vec<TargetByteRange>), String> {
    let mut source = String::new();
    let mut ranges = Vec::with_capacity(candidates.len());
    for candidate in candidates {
        if !source.is_empty() {
            source.push_str("\n\n");
        }
        let formatted = scatto_fmt::format(candidate.target_source.trim()).map_err(|error| {
            format!(
                "formatter rejected generated candidate {}: {error}",
                candidate.symbol
            )
        })?;
        let target = formatted.trim_end_matches('\n');
        let start = source.len() as u64;
        source.push_str(target);
        ranges.push(TargetByteRange {
            start,
            end: source.len() as u64,
        });
    }
    source.push('\n');
    Ok((source, ranges))
}

fn read_json_file(path: &Path, label: &str) -> Result<Value, String> {
    let bytes = read_regular_file(path, MAX_PLAN_ARTIFACT_BYTES, label)?;
    serde_json::from_slice(&bytes).map_err(|error| format!("{label} is invalid JSON: {error}"))
}

fn read_regular_file(path: &Path, maximum_bytes: u64, label: &str) -> Result<Vec<u8>, String> {
    let metadata =
        fs::symlink_metadata(path).map_err(|error| format!("cannot inspect {label}: {error}"))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(format!("{label} must be a regular non-symlink file"));
    }
    if metadata.len() > maximum_bytes {
        return Err(format!("{label} exceeds the {maximum_bytes}-byte limit"));
    }
    fs::read(path).map_err(|error| format!("cannot read {label}: {error}"))
}

fn prepare_verify_candidates(
    source_root: &Path,
    package: &Value,
    inventory: &Value,
    candidates: Vec<RewriteCandidate>,
) -> Result<Vec<PreparedVerifyCandidate>, String> {
    let symbols = package
        .get("symbols")
        .and_then(Value::as_array)
        .ok_or_else(|| "fresh migration IR symbols must be an array".to_owned())?;
    let files = inventory
        .get("files")
        .and_then(Value::as_array)
        .ok_or_else(|| "fresh Go inventory files must be an array".to_owned())?;
    let mut prepared = Vec::with_capacity(candidates.len());
    for candidate in candidates {
        let symbol = symbols
            .iter()
            .find(|symbol| {
                symbol.get("source_path").and_then(Value::as_str)
                    == Some(candidate.source_path.as_str())
                    && symbol.get("name").and_then(Value::as_str) == Some(candidate.symbol.as_str())
            })
            .ok_or_else(|| format!("fresh migration IR lost candidate {}", candidate.symbol))?;
        if symbol.get("kind").and_then(Value::as_str) != Some("function")
            || symbol.get("start_byte").and_then(Value::as_u64) != Some(candidate.source_start)
            || symbol.get("end_byte").and_then(Value::as_u64) != Some(candidate.source_end)
        {
            return Err(format!(
                "candidate span for {} is invalid",
                candidate.symbol
            ));
        }
        let parameters = parse_target_parameters(&candidate)?;
        let source_path = safe_source_path(source_root, &candidate.source_path)?;
        let source_bytes = read_regular_file(&source_path, 16 * 1024 * 1024, "Go source file")?;
        let expected_file_hash = files
            .iter()
            .find(|file| {
                file.get("path").and_then(Value::as_str) == Some(candidate.source_path.as_str())
            })
            .and_then(|file| file.get("sha256"))
            .and_then(Value::as_str)
            .ok_or_else(|| {
                format!(
                    "fresh Go inventory has no hash for {}",
                    candidate.source_path
                )
            })?;
        let actual_file_hash = format!("{:x}", Sha256::digest(&source_bytes));
        if actual_file_hash != expected_file_hash {
            return Err(format!(
                "Go source {} changed while verification prepared its fixtures",
                candidate.source_path
            ));
        }
        let start = usize::try_from(candidate.source_start)
            .map_err(|_| format!("candidate start for {} is out of range", candidate.symbol))?;
        let end = usize::try_from(candidate.source_end)
            .map_err(|_| format!("candidate end for {} is out of range", candidate.symbol))?;
        let declaration = source_bytes.get(start..end).ok_or_else(|| {
            format!(
                "candidate span for {} is outside its source file",
                candidate.symbol
            )
        })?;
        let declaration = std::str::from_utf8(declaration)
            .map_err(|_| format!("candidate span for {} is not valid UTF-8", candidate.symbol))?
            .trim();
        let expected_prefix = format!("{}(", candidate.symbol);
        if !declaration.starts_with(&expected_prefix) {
            return Err(format!(
                "candidate span for {} does not begin at its function name",
                candidate.symbol
            ));
        }
        let original_function = format!("func {declaration}");
        let fixtures = build_verify_fixtures(&candidate, &parameters)?;
        prepared.push(PreparedVerifyCandidate {
            candidate,
            original_function,
            fixtures,
        });
    }
    Ok(prepared)
}

fn safe_source_path(root: &Path, relative: &str) -> Result<PathBuf, String> {
    let relative_path = Path::new(relative);
    if relative_path.is_absolute() {
        return Err("Go source path must be relative to its module root".to_owned());
    }
    let mut path = root.to_path_buf();
    for component in relative_path.components() {
        let Component::Normal(name) = component else {
            return Err("Go source path contains a non-normal path component".to_owned());
        };
        path.push(name);
        let metadata = fs::symlink_metadata(&path)
            .map_err(|error| format!("cannot inspect Go source path: {error}"))?;
        if metadata.file_type().is_symlink() {
            return Err("Go source path contains a symlink".to_owned());
        }
    }
    let canonical = fs::canonicalize(&path)
        .map_err(|error| format!("cannot resolve Go source path: {error}"))?;
    if !canonical.starts_with(root) || !canonical.is_file() {
        return Err("Go source path escapes the selected module root".to_owned());
    }
    Ok(canonical)
}

fn parse_target_parameters(candidate: &RewriteCandidate) -> Result<Vec<VerifyParameter>, String> {
    let header = candidate
        .target_source
        .lines()
        .next()
        .ok_or_else(|| {
            format!(
                "candidate {} has no target function header",
                candidate.symbol
            )
        })?
        .trim();
    let header = header
        .strip_prefix("pub fn ")
        .or_else(|| header.strip_prefix("fn "))
        .ok_or_else(|| {
            format!(
                "candidate {} has an unsupported target function header",
                candidate.symbol
            )
        })?;
    let open = header
        .find('(')
        .ok_or_else(|| format!("candidate {} has no parameter list", candidate.symbol))?;
    let close = header[open + 1..]
        .find(')')
        .map(|index| open + 1 + index)
        .ok_or_else(|| {
            format!(
                "candidate {} has an unterminated parameter list",
                candidate.symbol
            )
        })?;
    let target_name = &header[..open];
    if target_name != candidate.target_name || !is_source_identifier(target_name) {
        return Err(format!(
            "candidate {} has an invalid target name",
            candidate.symbol
        ));
    }
    let result_type = if candidate.rule_id == "GO-002" {
        candidate
            .error
            .as_ref()
            .map(|error| format!("Result<Int, {}>", error.error_type))
            .unwrap_or_else(|| "Result<Int, Error>".to_owned())
    } else {
        verification_result_type(&candidate.rule_id).to_owned()
    };
    if header[close + 1..].trim() != format!("-> {result_type} {{") {
        return Err(format!(
            "candidate {} must return {result_type}",
            candidate.symbol
        ));
    }
    let raw_parameters = &header[open + 1..close];
    let parameters = if raw_parameters.trim().is_empty() {
        Vec::new()
    } else {
        raw_parameters
            .split(", ")
            .map(|parameter| {
                let (name, ty) = parameter.split_once(": ").ok_or_else(|| {
                    format!(
                        "candidate {} has an invalid target parameter",
                        candidate.symbol
                    )
                })?;
                if !is_source_identifier(name) || !matches!(ty, "Int" | "Bool") {
                    return Err(format!(
                        "candidate {} has an unsupported target parameter",
                        candidate.symbol
                    ));
                }
                Ok(VerifyParameter {
                    name: name.to_owned(),
                    ty: ty.to_owned(),
                })
            })
            .collect::<Result<Vec<_>, String>>()?
    };
    let supported = match candidate.rule_id.as_str() {
        "GO-002" => parameters.len() == 1 && parameters[0].ty == "Int",
        "GO-008" => parameters.len() == 1 && parameters[0].ty == "Int",
        "GO-009" => {
            (1..=4).contains(&parameters.len())
                && parameters.iter().all(|parameter| parameter.ty == "Bool")
        }
        "GO-011" => parameters.is_empty(),
        "GO-012" => parameters.len() == 1 && parameters[0].ty == "Int",
        "GO-013" => parameters.is_empty(),
        "GO-010" => {
            parameters.len() == 2 && parameters.iter().all(|parameter| parameter.ty == "Int")
        }
        _ => false,
    };
    if !supported {
        return Err(format!(
            "candidate {} has a signature outside its deterministic rule",
            candidate.symbol
        ));
    }
    Ok(parameters)
}

fn is_source_identifier(value: &str) -> bool {
    let mut bytes = value.bytes();
    matches!(bytes.next(), Some(b'a'..=b'z' | b'A'..=b'Z' | b'_'))
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn verification_result_type(rule_id: &str) -> &'static str {
    if rule_id == "GO-002" {
        "ErrorResult"
    } else if matches!(rule_id, "GO-012" | "GO-013") {
        "Int"
    } else {
        "Bool"
    }
}

fn build_verify_fixtures(
    candidate: &RewriteCandidate,
    parameters: &[VerifyParameter],
) -> Result<Vec<VerifyFixture>, String> {
    let raw_inputs: Vec<Vec<String>> = match candidate.rule_id.as_str() {
        "GO-008" => {
            let expression = candidate
                .target_source
                .lines()
                .find_map(|line| line.trim().strip_prefix("return "))
                .ok_or_else(|| {
                    format!("candidate {} has no return expression", candidate.symbol)
                })?;
            let parts = expression.split_whitespace().collect::<Vec<_>>();
            if parts.len() != 3
                || parts[0] != parameters[0].name
                || !matches!(parts[1], "<" | "<=" | ">" | ">=" | "==" | "!=")
            {
                return Err(format!(
                    "candidate {} has an unsupported GO-008 expression",
                    candidate.symbol
                ));
            }
            let literal = parts[2].parse::<i64>().map_err(|_| {
                format!(
                    "candidate {} has an unsupported GO-008 literal",
                    candidate.symbol
                )
            })?;
            let mut values = vec![
                i64::MIN,
                -1,
                0,
                1,
                i64::MAX,
                literal,
                literal.saturating_sub(1),
                literal.saturating_add(1),
            ];
            values.sort_unstable();
            values.dedup();
            values
                .into_iter()
                .map(|value| vec![value.to_string()])
                .collect()
        }
        "GO-009" => {
            let count = 1usize << parameters.len();
            (0..count)
                .map(|bits| {
                    (0..parameters.len())
                        .map(|index| {
                            if bits & (1 << index) == 0 {
                                "false"
                            } else {
                                "true"
                            }
                            .to_owned()
                        })
                        .collect()
                })
                .collect()
        }
        "GO-010" => {
            let values = [i64::MIN, -1, 0, 1, i64::MAX];
            values
                .iter()
                .flat_map(|left| {
                    values
                        .iter()
                        .map(move |right| vec![left.to_string(), right.to_string()])
                })
                .collect()
        }
        "GO-011" => vec![vec![]],
        "GO-012" => [i64::MIN, -1, 0, 1, i64::MAX]
            .into_iter()
            .map(|value| vec![value.to_string()])
            .collect(),
        "GO-002" => {
            let error = candidate.error.as_ref().ok_or_else(|| {
                format!(
                    "candidate {} is missing GO-002 error metadata",
                    candidate.symbol
                )
            })?;
            let mut values = vec![i64::MIN, i64::MAX, error.threshold];
            values.push(error.threshold.saturating_sub(1));
            values.push(error.threshold.saturating_add(1));
            values.sort_unstable();
            values.dedup();
            values
                .into_iter()
                .map(|value| vec![value.to_string()])
                .collect()
        }
        "GO-013" => vec![vec![]],
        _ => {
            return Err(format!(
                "candidate {} uses an unsupported verification rule",
                candidate.symbol
            ));
        }
    };
    Ok(raw_inputs
        .into_iter()
        .enumerate()
        .map(|(index, inputs)| {
            let expected_result = match candidate.rule_id.as_str() {
                "GO-002" => {
                    let error = candidate.error.as_ref().expect("GO-002 metadata validated");
                    inputs
                        .first()
                        .and_then(|input| input.parse::<i64>().ok())
                        .map(|value| {
                            let failed = match error.operator.as_str() {
                                "<" => value < error.threshold,
                                "<=" => value <= error.threshold,
                                ">" => value > error.threshold,
                                ">=" => value >= error.threshold,
                                "==" => value == error.threshold,
                                "!=" => value != error.threshold,
                                _ => false,
                            };
                            if failed {
                                FixtureResult::ErrorSentinel {
                                    tag: error.sentinel_tag.clone(),
                                    message: error.sentinel_message.clone(),
                                    message_matches: true,
                                }
                            } else {
                                FixtureResult::ErrorOk(value)
                            }
                        })
                }
                "GO-011" => candidate
                    .target_source
                    .lines()
                    .find_map(|line| line.trim().strip_prefix("return "))
                    .and_then(|value| match value {
                        "true" => Some(FixtureResult::Bool(true)),
                        "false" => Some(FixtureResult::Bool(false)),
                        _ => None,
                    }),
                "GO-012" => inputs
                    .first()
                    .and_then(|value| value.parse::<i64>().ok())
                    .map(FixtureResult::Int),
                "GO-013" => candidate
                    .target_source
                    .lines()
                    .find_map(|line| line.trim().strip_prefix("return "))
                    .and_then(|value| value.parse::<i64>().ok())
                    .map(FixtureResult::Int),
                _ => None,
            };
            VerifyFixture {
                id: format!(
                    "{}-{}-{index:04}",
                    candidate.rule_id.to_ascii_lowercase(),
                    candidate.target_name
                ),
                inputs,
                kind: "automatic",
                expected_result,
            }
        })
        .collect())
}

fn append_custom_fixtures(
    path: &str,
    candidates: &mut [PreparedVerifyCandidate],
) -> Result<usize, String> {
    let bytes = read_regular_file(
        Path::new(path),
        MAX_CUSTOM_FIXTURE_FILE_BYTES,
        "custom fixture file",
    )?;
    let document: Value = serde_json::from_slice(&bytes)
        .map_err(|error| format!("custom fixture file is invalid JSON: {error}"))?;
    if !has_exact_json_keys(&document, &["schema", "fixtures"])
        || document.get("schema").and_then(Value::as_u64) != Some(1)
    {
        return Err("expected schema-v1 object with exactly `schema` and `fixtures`".to_owned());
    }
    let groups = document
        .get("fixtures")
        .and_then(Value::as_array)
        .filter(|groups| !groups.is_empty() && groups.len() <= MAX_VERIFY_CANDIDATES)
        .ok_or_else(|| {
            format!("fixtures must contain 1..={MAX_VERIFY_CANDIDATES} symbol entries")
        })?;

    let mut seen_symbols = std::collections::BTreeSet::new();
    let mut total_custom = 0usize;
    for group in groups {
        if !has_exact_json_keys(group, &["symbol", "cases"]) {
            return Err("each fixture entry must contain exactly `symbol` and `cases`".to_owned());
        }
        let symbol = group
            .get("symbol")
            .and_then(Value::as_str)
            .filter(|symbol| !symbol.is_empty())
            .ok_or_else(|| "fixture symbol must be a nonempty source function name".to_owned())?;
        if !seen_symbols.insert(symbol.to_owned()) {
            return Err(format!("custom fixtures repeat symbol {symbol}"));
        }
        let candidate = candidates
            .iter_mut()
            .find(|candidate| candidate.candidate.symbol == symbol)
            .ok_or_else(|| format!("custom fixtures name unsupported candidate {symbol}"))?;
        let parameters = parse_target_parameters(&candidate.candidate)?;
        let cases = group
            .get("cases")
            .and_then(Value::as_array)
            .filter(|cases| {
                !cases.is_empty() && cases.len() <= MAX_CUSTOM_FIXTURES_PER_SYMBOL
            })
            .ok_or_else(|| {
                format!(
                    "custom fixture cases for {symbol} must contain 1..={MAX_CUSTOM_FIXTURES_PER_SYMBOL} entries"
                )
            })?;
        let mut seen_ids = std::collections::BTreeSet::new();
        for case in cases {
            let has_expected = case
                .as_object()
                .is_some_and(|object| object.contains_key("expected"));
            if !(has_exact_json_keys(case, &["id", "inputs"])
                || has_exact_json_keys(case, &["id", "inputs", "expected"]))
            {
                return Err(format!(
                    "each custom case for {symbol} needs `id`, `inputs`, and optional boolean `expected` only"
                ));
            }
            let id = case
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| {
                    !id.is_empty()
                        && id.len() <= MAX_CUSTOM_FIXTURE_ID_BYTES
                        && id.bytes().all(|byte| {
                            byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')
                        })
                })
                .ok_or_else(|| {
                    format!(
                        "custom case id for {symbol} must be 1..={MAX_CUSTOM_FIXTURE_ID_BYTES} ASCII letters, digits, `-` or `_`"
                    )
                })?;
            if !seen_ids.insert(id.to_owned()) {
                return Err(format!("custom fixtures repeat case id {id} for {symbol}"));
            }
            let expected_result = if has_expected {
                let expected = case.get("expected").expect("key presence checked");
                Some(if candidate.candidate.rule_id == "GO-002" {
                    parse_custom_go002_expected(expected, &candidate.candidate)?
                } else if verification_result_type(&candidate.candidate.rule_id) == "Int" {
                    FixtureResult::Int(expected.as_i64().ok_or_else(|| {
                        format!(
                            "custom case {id} expected result must be a signed 64-bit JSON integer"
                        )
                    })?)
                } else {
                    FixtureResult::Bool(expected.as_bool().ok_or_else(|| {
                        format!("custom case {id} expected result must be a JSON boolean")
                    })?)
                })
            } else {
                None
            };
            let values = case
                .get("inputs")
                .and_then(Value::as_array)
                .filter(|values| values.len() == parameters.len())
                .ok_or_else(|| {
                    format!(
                        "custom case {id} for {symbol} must provide exactly {} inputs",
                        parameters.len()
                    )
                })?;
            let mut inputs = Vec::with_capacity(parameters.len());
            for (index, (value, parameter)) in values.iter().zip(&parameters).enumerate() {
                let rendered = match parameter.ty.as_str() {
                    "Bool" => value
                        .as_bool()
                        .map(|value| value.to_string())
                        .ok_or_else(|| format!("custom case {id} input {index} for {symbol} must be a JSON boolean"))?,
                    "Int" => value
                        .as_i64()
                        .map(|value| value.to_string())
                        .ok_or_else(|| format!("custom case {id} input {index} for {symbol} must be a signed 64-bit JSON integer"))?,
                    _ => return Err(format!("custom case {id} for {symbol} uses unsupported parameter type {}", parameter.ty)),
                };
                inputs.push(rendered);
            }
            total_custom += 1;
            if total_custom > MAX_CUSTOM_FIXTURE_CASES {
                return Err(format!(
                    "custom fixtures exceed the {MAX_CUSTOM_FIXTURE_CASES}-case total limit"
                ));
            }
            candidate.fixtures.push(VerifyFixture {
                id: format!("custom-{}-{id}", candidate.candidate.target_name),
                inputs,
                kind: "custom",
                expected_result,
            });
        }
    }
    Ok(total_custom)
}

fn parse_custom_go002_expected(
    value: &Value,
    candidate: &RewriteCandidate,
) -> Result<FixtureResult, String> {
    let error = candidate
        .error
        .as_ref()
        .ok_or_else(|| "GO-002 candidate has no error metadata".to_owned())?;
    if value.get("kind").and_then(Value::as_str) == Some("ok")
        && has_exact_json_keys(value, &["kind", "value"])
    {
        return value["value"]
            .as_i64()
            .map(FixtureResult::ErrorOk)
            .ok_or_else(|| "GO-002 expected ok result needs a signed 64-bit value".to_owned());
    }
    if value.get("kind").and_then(Value::as_str) == Some("error")
        && has_exact_json_keys(value, &["kind", "tag", "message"])
    {
        let tag = value["tag"]
            .as_str()
            .ok_or_else(|| "GO-002 expected error tag must be a string".to_owned())?;
        let message = value["message"]
            .as_str()
            .ok_or_else(|| "GO-002 expected error message must be a string".to_owned())?;
        if tag != error.sentinel_tag || message != error.sentinel_message {
            return Err(
                "GO-002 custom expected error must match the candidate sentinel tag and message"
                    .to_owned(),
            );
        }
        return Ok(FixtureResult::ErrorSentinel {
            tag: tag.to_owned(),
            message: message.to_owned(),
            message_matches: true,
        });
    }
    Err(
        "GO-002 expected result must be {kind: ok, value} or {kind: error, tag, message}"
            .to_owned(),
    )
}

fn has_exact_json_keys(value: &Value, expected: &[&str]) -> bool {
    let Some(object) = value.as_object() else {
        return false;
    };
    object.len() == expected.len() && expected.iter().all(|key| object.contains_key(*key))
}

fn render_go_fixture_source(candidates: &[PreparedVerifyCandidate]) -> Result<String, String> {
    let used_names = candidates
        .iter()
        .flat_map(|candidate| {
            std::iter::once(candidate.candidate.symbol.as_str()).chain(
                candidate
                    .candidate
                    .error
                    .iter()
                    .map(|error| error.sentinel_name.as_str()),
            )
        })
        .collect::<std::collections::BTreeSet<_>>();
    let fmt_alias = fresh_verify_alias("scattoVerifyFmt", &used_names)?;
    let has_go002 = candidates
        .iter()
        .any(|candidate| candidate.candidate.rule_id == "GO-002");
    let errors_alias = if has_go002 {
        Some(fresh_verify_alias("scattoVerifyErrors", &used_names)?)
    } else {
        None
    };
    let mut source = if let Some(errors_alias) = &errors_alias {
        format!(
            "package main\n\nimport (\n    {fmt_alias} \"fmt\"\n    {errors_alias} \"errors\"\n)\n\n"
        )
    } else {
        format!("package main\n\nimport {fmt_alias} \"fmt\"\n\n")
    };
    let mut sentinels = std::collections::BTreeMap::new();
    for candidate in candidates {
        if let Some(error) = &candidate.candidate.error
            && let Some(existing) = sentinels.insert(
                error.sentinel_name.as_str(),
                error.sentinel_message.as_str(),
            )
            && existing != error.sentinel_message
        {
            return Err(format!(
                "GO-002 sentinel {} has inconsistent messages",
                error.sentinel_name
            ));
        }
        source.push_str(&candidate.original_function);
        source.push_str("\n\n");
    }
    if let Some(errors_alias) = &errors_alias {
        for (name, message) in sentinels {
            let quoted = serde_json::to_string(message).map_err(|error| error.to_string())?;
            writeln!(source, "var {name} = {errors_alias}.New({quoted})\n")
                .map_err(|error| error.to_string())?;
        }
    }
    source.push_str("func main() {\n");
    let mut output_index = 0usize;
    for candidate in candidates {
        if !is_source_identifier(&candidate.candidate.symbol) {
            return Err(format!(
                "Go candidate name {} is not a plain identifier",
                candidate.candidate.symbol
            ));
        }
        for fixture in &candidate.fixtures {
            let index = output_index;
            output_index += 1;
            if candidate.candidate.rule_id == "GO-002" {
                let error = candidate
                    .candidate
                    .error
                    .as_ref()
                    .expect("validated GO-002 metadata");
                writeln!(source,
                    "    value_{index}, err_{index} := {}({})\n    if err_{index} == nil {{\n        {fmt_alias}.Println({})\n        {fmt_alias}.Println(value_{index})\n    }} else if err_{index} == {} {{\n        {fmt_alias}.Println({})\n        {fmt_alias}.Println(err_{index}.Error() == {})\n    }} else {{\n        {fmt_alias}.Println({})\n        {fmt_alias}.Println(err_{index}.Error() == {})\n    }}",
                    candidate.candidate.symbol,
                    fixture.inputs.join(", "),
                    serde_json::to_string(&format!("{}|ok", fixture.id)).map_err(|e| e.to_string())?,
                    error.sentinel_name,
                    serde_json::to_string(&format!("{}|err|{}", fixture.id, error.sentinel_tag)).map_err(|e| e.to_string())?,
                    serde_json::to_string(&error.sentinel_message).map_err(|e| e.to_string())?,
                    serde_json::to_string(&format!("{}|unexpected-error", fixture.id)).map_err(|e| e.to_string())?,
                    serde_json::to_string(&error.sentinel_message).map_err(|e| e.to_string())?,
                ).map_err(|error| error.to_string())?;
            } else if verification_result_type(&candidate.candidate.rule_id) == "Int" {
                writeln!(
                    source,
                    "    {fmt_alias}.Printf(\"{}=%d\\n\", {}({}))",
                    fixture.id,
                    candidate.candidate.symbol,
                    fixture.inputs.join(", ")
                )
                .map_err(|error| error.to_string())?;
            } else {
                writeln!(
                    source,
                    "    {fmt_alias}.Printf(\"{}=%t\\n\", {}({}))",
                    fixture.id,
                    candidate.candidate.symbol,
                    fixture.inputs.join(", ")
                )
                .map_err(|error| error.to_string())?;
            }
        }
    }
    source.push_str("}\n");
    Ok(source)
}

fn render_scatto_fixture_source(candidates: &[PreparedVerifyCandidate]) -> Result<String, String> {
    let used_names = candidates
        .iter()
        .flat_map(|candidate| {
            std::iter::once(candidate.candidate.target_name.as_str()).chain(
                candidate
                    .candidate
                    .error
                    .iter()
                    .map(|error| error.error_type.as_str()),
            )
        })
        .collect::<std::collections::BTreeSet<_>>();
    let io_alias = fresh_verify_alias("verify_io", &used_names)?;
    let mut source = format!("import std.io as {io_alias}\n\n");
    for candidate in candidates {
        source.push_str(candidate.candidate.target_source.trim());
        source.push_str("\n\n");
    }
    let has_go002 = candidates
        .iter()
        .any(|candidate| candidate.candidate.rule_id == "GO-002");
    let (ok_helper, error_helper) = if has_go002 {
        let ok_helper = fresh_verify_alias("verify_go002_ok", &used_names)?;
        let error_helper = fresh_verify_alias("verify_go002_error", &used_names)?;
        writeln!(source,
            "fn {ok_helper}(marker: String, value: Int) -> Unit effects [Console] {{ {io_alias}.print(marker); {io_alias}.print_int(value) }}\nfn {error_helper}(marker: String, message: String, expected: String) -> Unit effects [Console] {{ {io_alias}.print(marker); let _ = match message == expected {{ true => {io_alias}.print(\"true\"), false => {io_alias}.print(\"false\") }} }}\n"
        ).map_err(|error| error.to_string())?;
        (Some(ok_helper), Some(error_helper))
    } else {
        (None, None)
    };
    source.push_str("fn main() -> Unit effects [Console] {\n");
    for candidate in candidates {
        for fixture in &candidate.fixtures {
            if candidate.candidate.rule_id == "GO-002" {
                let error = candidate
                    .candidate
                    .error
                    .as_ref()
                    .expect("validated GO-002 metadata");
                let ok_helper = ok_helper.as_deref().expect("GO-002 helper exists");
                let error_helper = error_helper.as_deref().expect("GO-002 helper exists");
                writeln!(source,
                    "    let _ = match {}({}) {{\n        Ok(value) => {ok_helper}(\"{}|ok\", value),\n        Err({}.{}(message)) => {error_helper}(\"{}|err|{}\", message, {}),\n    }}",
                    candidate.candidate.target_name,
                    fixture.inputs.join(", "),
                    fixture.id,
                    error.error_type,
                    error.sentinel_tag,
                    fixture.id,
                    error.sentinel_tag,
                    scatto_string_literal(&error.sentinel_message),
                ).map_err(|error| error.to_string())?;
            } else if verification_result_type(&candidate.candidate.rule_id) == "Int" {
                writeln!(
                    source,
                    "    {io_alias}.print_int({}({}))",
                    candidate.candidate.target_name,
                    fixture.inputs.join(", ")
                )
                .map_err(|error| error.to_string())?;
            } else {
                writeln!(
                    source,
                    "    let _ = match {}({}) {{\n        true => {io_alias}.print(\"{}=true\"),\n        false => {io_alias}.print(\"{}=false\"),\n    }}",
                    candidate.candidate.target_name,
                    fixture.inputs.join(", "),
                    fixture.id,
                    fixture.id
                )
                .map_err(|error| error.to_string())?;
            }
        }
    }
    source.push_str("}\n");
    Ok(source)
}

fn fresh_verify_alias(
    base: &str,
    used: &std::collections::BTreeSet<&str>,
) -> Result<String, String> {
    if !used.contains(base) {
        return Ok(base.to_owned());
    }
    for suffix in 0..=MAX_VERIFY_CANDIDATES {
        let candidate = format!("{base}{suffix}");
        if !used.contains(candidate.as_str()) {
            return Ok(candidate);
        }
    }
    Err("cannot choose a temporary fixture import alias".to_owned())
}

fn scatto_string_literal(value: &str) -> String {
    let mut literal = String::with_capacity(value.len() + 2);
    literal.push('"');
    for character in value.chars() {
        match character {
            '"' => literal.push_str("\\\""),
            '\\' => literal.push_str("\\\\"),
            '\n' => literal.push_str("\\n"),
            '\r' => literal.push_str("\\r"),
            '\t' => literal.push_str("\\t"),
            character if character.is_control() => {
                use std::fmt::Write as _;
                let _ = write!(literal, "\\u{{{:x}}}", character as u32);
            }
            character => literal.push(character),
        }
    }
    literal.push('"');
    literal
}

#[derive(Clone, Copy)]
struct VerifyStages {
    source_compilation: &'static str,
    target_type_check: &'static str,
    target_compilation: &'static str,
    source_execution: &'static str,
    target_execution: &'static str,
}

impl VerifyStages {
    fn not_run() -> Self {
        Self {
            source_compilation: "not_run",
            target_type_check: "not_run",
            target_compilation: "not_run",
            source_execution: "not_run",
            target_execution: "not_run",
        }
    }

    fn passed() -> Self {
        Self {
            source_compilation: "passed",
            target_type_check: "passed",
            target_compilation: "passed",
            source_execution: "passed",
            target_execution: "passed",
        }
    }
}

struct VerifyFailure {
    status: &'static str,
    stage: &'static str,
    message: String,
    stages: VerifyStages,
}

fn verify_stage_failure(
    status: &'static str,
    stage: &'static str,
    message: String,
    mut stages: VerifyStages,
) -> Box<VerifyFailure> {
    match stage {
        "source_compilation" => stages.source_compilation = "failed",
        "target_type_check" => stages.target_type_check = "failed",
        "target_compilation" => stages.target_compilation = "failed",
        "source_execution" => stages.source_execution = "failed",
        "target_execution" => stages.target_execution = "failed",
        _ => {}
    }
    Box::new(VerifyFailure {
        status,
        stage,
        message,
        stages,
    })
}

fn run_verify_fixtures(
    go_directory: &Path,
    target_directory: &Path,
    temporary_root: &Path,
    go_cache: &Path,
    runtime_archive: &Path,
    scatto_executable: &Path,
) -> Result<(String, String), Box<VerifyFailure>> {
    let mut stages = VerifyStages::not_run();
    let go_binary = go_directory.join(if cfg!(windows) {
        "go-fixture.exe"
    } else {
        "go-fixture"
    });
    let mut go_build = Command::new("go");
    go_build
        .arg("build")
        .arg("-trimpath")
        .arg("-o")
        .arg(&go_binary)
        .arg("main.go")
        .current_dir(go_directory);
    let output = isolated_verify_command(go_build, temporary_root, go_cache, runtime_archive)
        .map_err(|message| {
            verify_stage_failure(
                "source_compile_failed",
                "source_compilation",
                message,
                stages,
            )
        })?;
    if !output.status.success() {
        return Err(verify_stage_failure(
            "source_compile_failed",
            "source_compilation",
            verify_process_failure("Go fixture compilation", &output),
            stages,
        ));
    }
    stages.source_compilation = "passed";

    let mut scatto_check = Command::new(scatto_executable);
    scatto_check.arg("check").current_dir(target_directory);
    let output = isolated_verify_command(scatto_check, temporary_root, go_cache, runtime_archive)
        .map_err(|message| {
        verify_stage_failure(
            "target_type_check_failed",
            "target_type_check",
            message,
            stages,
        )
    })?;
    if !output.status.success() {
        return Err(verify_stage_failure(
            "target_type_check_failed",
            "target_type_check",
            verify_process_failure("Scatto fixture type-check", &output),
            stages,
        ));
    }
    stages.target_type_check = "passed";

    let mut scatto_build = Command::new(scatto_executable);
    scatto_build.arg("build").current_dir(target_directory);
    let output = isolated_verify_command(scatto_build, temporary_root, go_cache, runtime_archive)
        .map_err(|message| {
        verify_stage_failure(
            "target_compile_failed",
            "target_compilation",
            message,
            stages,
        )
    })?;
    if !output.status.success() {
        return Err(verify_stage_failure(
            "target_compile_failed",
            "target_compilation",
            verify_process_failure("Scatto fixture compilation", &output),
            stages,
        ));
    }
    stages.target_compilation = "passed";

    let target_binary = target_directory.join(if cfg!(windows) {
        "dist/program.exe"
    } else {
        "dist/program"
    });
    let mut go_run = Command::new(&go_binary);
    go_run.current_dir(go_directory);
    let source_output = isolated_verify_command(go_run, temporary_root, go_cache, runtime_archive)
        .map_err(|message| {
            verify_stage_failure(
                "source_execution_failed",
                "source_execution",
                message,
                stages,
            )
        })?;
    if !source_output.status.success() {
        return Err(verify_stage_failure(
            "source_execution_failed",
            "source_execution",
            verify_process_failure("Go fixture execution", &source_output),
            stages,
        ));
    }
    stages.source_execution = "passed";
    let mut target_run = Command::new(&target_binary);
    target_run.current_dir(target_directory);
    let target_output =
        isolated_verify_command(target_run, temporary_root, go_cache, runtime_archive).map_err(
            |message| {
                verify_stage_failure(
                    "target_execution_failed",
                    "target_execution",
                    message,
                    stages,
                )
            },
        )?;
    if !target_output.status.success() {
        return Err(verify_stage_failure(
            "target_execution_failed",
            "target_execution",
            verify_process_failure("Scatto fixture execution", &target_output),
            stages,
        ));
    }
    stages.target_execution = "passed";
    let source_output = verify_stdout(&source_output).map_err(|message| VerifyFailure {
        status: "invalid_fixture_output",
        stage: "source_execution",
        message,
        stages,
    })?;
    let target_output = verify_stdout(&target_output).map_err(|message| VerifyFailure {
        status: "invalid_fixture_output",
        stage: "target_execution",
        message,
        stages,
    })?;
    Ok((source_output, target_output))
}

fn isolated_verify_command(
    mut command: Command,
    temporary_root: &Path,
    go_cache: &Path,
    runtime_archive: &Path,
) -> Result<Output, String> {
    let path =
        env::var_os("PATH").unwrap_or_else(|| OsString::from("/usr/bin:/bin:/usr/sbin:/sbin"));
    let home = temporary_root.join("home");
    let scatto_home = temporary_root.join("scatto-home");
    for directory in [&home, &scatto_home] {
        fs::create_dir_all(directory)
            .map_err(|error| format!("cannot prepare isolated home: {error}"))?;
    }
    command
        .env_clear()
        .env("PATH", path)
        .env("HOME", home)
        .env("TMPDIR", temporary_root)
        .env("GOCACHE", go_cache)
        .env("GOMODCACHE", go_cache.join("modules"))
        .env("GO111MODULE", "off")
        .env("GOTOOLCHAIN", "local")
        .env("GOWORK", "off")
        .env("GOPROXY", "off")
        .env("GOSUMDB", "off")
        .env("SCATTO_HOME", scatto_home)
        .env("SCATTO_RUNTIME_ARCHIVE", runtime_archive)
        .env("TZ", "UTC")
        .env("LC_ALL", "C")
        .env("LANG", "C")
        .env("NO_COLOR", "1");
    command
        .output()
        .map_err(|error| format!("cannot start generated verification process: {error}"))
}

fn verify_process_failure(stage: &str, output: &Output) -> String {
    let bytes = &output.stderr[..output.stderr.len().min(MAX_VERIFY_ERROR_BYTES)];
    let detail = String::from_utf8_lossy(bytes).trim().to_owned();
    if detail.is_empty() {
        format!("{stage} failed with {}", output.status)
    } else {
        format!("{stage} failed with {}: {detail}", output.status)
    }
}

fn verify_stdout(output: &Output) -> Result<String, String> {
    if output.stdout.len() > MAX_VERIFY_OUTPUT_BYTES {
        return Err("generated verification output exceeds the 256 KiB limit".to_owned());
    }
    String::from_utf8(output.stdout.clone())
        .map_err(|_| "generated verification output is not valid UTF-8".to_owned())
}

fn build_verification_report(
    module: &str,
    snapshot_hash: &str,
    candidates: &[PreparedVerifyCandidate],
    source_output: &str,
    target_output: &str,
) -> Result<Value, String> {
    let total = candidates
        .iter()
        .map(|candidate| candidate.fixtures.len())
        .sum::<usize>();
    let custom_fixture_count = candidates
        .iter()
        .flat_map(|candidate| &candidate.fixtures)
        .filter(|fixture| fixture.kind == "custom")
        .count();
    let automatic_fixture_count = total - custom_fixture_count;
    let source_results = parse_fixture_results(source_output, candidates, true)?;
    let target_results = parse_fixture_results(target_output, candidates, false)?;
    if source_results.len() != total || target_results.len() != total {
        return Err("generated programs returned an inconsistent fixture result count".to_owned());
    }
    let mut result_index = 0;
    let mut failed = false;
    let mut symbols = Vec::with_capacity(candidates.len());
    for candidate in candidates {
        let mut cases = Vec::with_capacity(candidate.fixtures.len());
        for fixture in &candidate.fixtures {
            let source_result = source_results[result_index].clone();
            let target_result = target_results[result_index].clone();
            let matched = source_result == target_result
                && fixture
                    .expected_result
                    .as_ref()
                    .is_none_or(|expected| &source_result == expected);
            failed |= !matched;
            let mut case = json!({
                "id": fixture.id,
                "kind": fixture.kind,
                "inputs": fixture.inputs,
                "source_result": source_result.to_json(),
                "target_result": target_result.to_json(),
                "matched": matched,
            });
            if let Some(expected) = &fixture.expected_result {
                case["expected_result"] = expected.to_json();
            }
            cases.push(case);
            result_index += 1;
        }
        let candidate_failed = cases.iter().any(|case| case["matched"] == false);
        symbols.push(json!({
            "symbol": candidate.candidate.symbol,
            "source_path": candidate.candidate.source_path,
            "rule_id": candidate.candidate.rule_id,
            "status": if candidate_failed { "fixture_failed" } else { "fixtures_passed" },
            "fixture_count": cases.len(),
            "cases": cases,
        }));
    }
    Ok(json!({
        "schema": 1,
        "status": if failed { "fixture_failed" } else { "fixture_passed" },
        "source_language": "go",
        "module": module,
        "snapshot_hash": snapshot_hash,
        "execution_approved": true,
        "offline": true,
        "source_project_tests": "not_run",
        "source_compilation": "passed",
        "target_type_check": "passed",
        "target_compilation": "passed",
        "source_execution": "passed",
        "target_execution": "passed",
        "fixture_count": total,
        "automatic_fixture_count": automatic_fixture_count,
        "custom_fixture_count": custom_fixture_count,
        "candidate_count": candidates.len(),
        "planned_fixture_count": total,
        "symbols": symbols,
        "limitations": [
            "finite generated fixtures are evidence only for their recorded inputs",
            "the original Go project entrypoint, tests, imports and build scripts were not executed",
            "generated processes use filtered environments but are not an OS sandbox"
        ]
    }))
}

fn parse_fixture_results(
    output: &str,
    candidates: &[PreparedVerifyCandidate],
    source_side: bool,
) -> Result<Vec<FixtureResult>, String> {
    let bytes = output.as_bytes();
    let mut cursor = 0usize;
    let mut results = Vec::new();
    for candidate in candidates {
        for fixture in &candidate.fixtures {
            if candidate.candidate.rule_id == "GO-002" {
                let error = candidate.candidate.error.as_ref().ok_or_else(|| {
                    format!(
                        "candidate {} is missing GO-002 error metadata",
                        candidate.candidate.symbol
                    )
                })?;
                let marker = take_protocol_line(bytes, &mut cursor)?;
                if marker == format!("{}|ok", fixture.id) {
                    let value = take_protocol_line(bytes, &mut cursor)?
                        .parse::<i64>()
                        .map_err(|_| "generated GO-002 success value is not Int".to_owned())?;
                    results.push(FixtureResult::ErrorOk(value));
                } else if marker == format!("{}|unexpected-error", fixture.id) {
                    let message_matches =
                        parse_fixture_bool(take_protocol_line(bytes, &mut cursor)?)?;
                    results.push(FixtureResult::ErrorSentinel {
                        tag: "<unexpected>".to_owned(),
                        message: error.sentinel_message.clone(),
                        message_matches,
                    });
                } else if let Some(tag) = marker.strip_prefix(&format!("{}|err|", fixture.id)) {
                    let message_matches =
                        parse_fixture_bool(take_protocol_line(bytes, &mut cursor)?)?;
                    results.push(FixtureResult::ErrorSentinel {
                        tag: tag.to_owned(),
                        message: error.sentinel_message.clone(),
                        message_matches,
                    });
                } else {
                    return Err(format!(
                        "generated GO-002 {} output marker is malformed",
                        if source_side { "Go" } else { "Scatto" }
                    ));
                }
            } else {
                let line = take_protocol_line(bytes, &mut cursor)?;
                results.push(if source_side {
                    parse_go_fixture_result(line, &fixture.id, &candidate.candidate.rule_id)?
                } else {
                    parse_scatto_fixture_result(line, &fixture.id, &candidate.candidate.rule_id)?
                });
            }
        }
    }
    if cursor != bytes.len() {
        return Err("generated fixture output contains extra lines".to_owned());
    }
    Ok(results)
}

fn take_protocol_line<'a>(bytes: &'a [u8], cursor: &mut usize) -> Result<&'a str, String> {
    let relative_end = bytes
        .get(*cursor..)
        .and_then(|remaining| remaining.iter().position(|byte| *byte == b'\n'))
        .ok_or_else(|| "generated fixture output ended before a line terminator".to_owned())?;
    let end = *cursor + relative_end;
    let line = std::str::from_utf8(&bytes[*cursor..end])
        .map_err(|_| "generated fixture protocol line is not UTF-8".to_owned())?;
    *cursor = end + 1;
    Ok(line)
}

fn parse_fixture_bool(value: &str) -> Result<bool, String> {
    match value {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err("generated GO-002 message comparison is not Bool".to_owned()),
    }
}

fn build_verification_failure_report(
    module: &str,
    snapshot_hash: &str,
    candidates: &[PreparedVerifyCandidate],
    planned_fixture_count: usize,
    failure: &VerifyFailure,
) -> Value {
    let custom_fixture_count = candidates
        .iter()
        .flat_map(|candidate| &candidate.fixtures)
        .filter(|fixture| fixture.kind == "custom")
        .count();
    let automatic_fixture_count = planned_fixture_count - custom_fixture_count;
    json!({
        "schema": 1,
        "status": failure.status,
        "source_language": "go",
        "module": module,
        "snapshot_hash": snapshot_hash,
        "execution_approved": true,
        "offline": true,
        "source_project_tests": "not_run",
        "source_compilation": failure.stages.source_compilation,
        "target_type_check": failure.stages.target_type_check,
        "target_compilation": failure.stages.target_compilation,
        "source_execution": failure.stages.source_execution,
        "target_execution": failure.stages.target_execution,
        "fixture_count": 0,
        "automatic_fixture_count": automatic_fixture_count,
        "custom_fixture_count": custom_fixture_count,
        "candidate_count": candidates.len(),
        "planned_fixture_count": planned_fixture_count,
        "symbols": [],
        "error": {"stage": failure.stage, "message": failure.message},
        "limitations": [
            "finite generated fixtures are evidence only for their recorded inputs",
            "the original Go project entrypoint, tests, imports and build scripts were not executed",
            "generated processes use filtered environments but are not an OS sandbox"
        ]
    })
}

fn parse_go_fixture_result(
    line: &str,
    fixture_id: &str,
    rule_id: &str,
) -> Result<FixtureResult, String> {
    let value = line
        .strip_prefix(fixture_id)
        .and_then(|value| value.strip_prefix('='))
        .ok_or_else(|| format!("generated Go fixture output for {fixture_id} is malformed"))?;
    if verification_result_type(rule_id) == "Int" {
        value
            .parse::<i64>()
            .map(FixtureResult::Int)
            .map_err(|_| format!("generated Go fixture result for {fixture_id} is not Int"))
    } else {
        match value {
            "true" => Ok(FixtureResult::Bool(true)),
            "false" => Ok(FixtureResult::Bool(false)),
            _ => Err(format!(
                "generated Go fixture result for {fixture_id} is not Bool"
            )),
        }
    }
}

fn parse_scatto_fixture_result(
    line: &str,
    fixture_id: &str,
    rule_id: &str,
) -> Result<FixtureResult, String> {
    if verification_result_type(rule_id) == "Int" {
        return line
            .parse::<i64>()
            .map(FixtureResult::Int)
            .map_err(|_| format!("generated Scatto fixture result for {fixture_id} is not Int"));
    }
    match line
        .strip_prefix(fixture_id)
        .and_then(|value| value.strip_prefix('='))
    {
        Some("true") => Ok(FixtureResult::Bool(true)),
        Some("false") => Ok(FixtureResult::Bool(false)),
        _ => Err(format!(
            "generated Scatto fixture output for {fixture_id} is malformed"
        )),
    }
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
        if !matches!(
            rule_id.as_str(),
            "GO-002" | "GO-008" | "GO-009" | "GO-010" | "GO-011" | "GO-012" | "GO-013"
        ) {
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
        let error = if rule_id == "GO-002" {
            let metadata_string = |field: &str| string(candidate, field);
            let error_type = metadata_string("error_type")?;
            let sentinel_name = metadata_string("sentinel_name")?;
            let sentinel_tag = metadata_string("sentinel_tag")?;
            let sentinel_message = metadata_string("sentinel_message")?;
            let operator = metadata_string("error_operator")?;
            let threshold = candidate
                .get("error_threshold")
                .and_then(Value::as_i64)
                .ok_or_else(|| format!("module {import_path} has invalid error_threshold"))?;
            if !matches!(operator.as_str(), "<" | "<=" | ">" | ">=" | "==" | "!=")
                || !is_source_identifier(&sentinel_name)
                || !is_source_identifier(&sentinel_tag)
                || !is_source_identifier(&error_type)
                || sentinel_message.len() > 4096
            {
                return Err(format!(
                    "module {import_path} has invalid GO-002 error metadata"
                ));
            }
            Some(GoErrorMetadata {
                error_type,
                sentinel_name,
                sentinel_tag,
                sentinel_message,
                operator,
                threshold,
            })
        } else {
            None
        };
        candidates.push(RewriteCandidate {
            source_path: string(symbol, "source_path")?,
            source_start,
            source_end,
            symbol: string(symbol, "name")?,
            rule_id,
            target_name: string(candidate, "target_name")?,
            target_source: string(candidate, "target_source")?,
            error,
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
    go_cache: Option<&Path>,
) -> Result<(String, Value, Value, Value), String> {
    let temporary = TemporaryDirectory::create(parent, "scatto-snapshot")
        .map_err(|error| format!("cannot create snapshot staging directory: {error}"))?;
    let output = temporary.path.join("scan");
    let mut command = Command::new(importer);
    command
        .env_clear()
        .env("GOPROXY", "off")
        .env("GOSUMDB", "off");
    if let Some(cache) = go_cache {
        command.env("GOCACHE", cache);
    } else if let Some(cache) = env::var_os("GOCACHE") {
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
    Ok((summary.snapshot_hash, artifacts.0, artifacts.1, artifacts.2))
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
    let (source, target_ranges) = converted_target_source_and_ranges(candidates)?;
    fs::write(staging.join("src/converted.sctt"), source).map_err(|error| error.to_string())?;
    let project = Project::open(staging).map_err(|error| error.to_string())?;
    let checked = project.check().map_err(|error| error.to_string())?;
    if !checked.success() {
        return Err(checked.report().render_human());
    }
    let converted = candidates
        .iter()
        .zip(target_ranges)
        .map(|(candidate, target_range)| {
            json!({
                "source_path": candidate.source_path,
                "start_byte": candidate.source_start,
                "end_byte": candidate.source_end,
                "symbol": candidate.symbol,
                "rule_id": candidate.rule_id,
                "target_path": "src/converted.sctt",
                "target_start_byte": target_range.start,
                "target_end_byte": target_range.end,
                "target_name": candidate.target_name,
                "status": "type_checked_equivalence_unverified",
            })
        })
        .collect::<Vec<_>>();
    let report = json!({
        "schema": 2,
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
        "limitations": ["only exact deterministic GO-002, GO-008, GO-009, GO-010, GO-011, GO-012 and GO-013 candidates converted", "GO-002 error conversion is limited to immutable package sentinels and remains unverified", "Go source was not executed", "behavior equivalence was not tested"],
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
    fn deterministic_converter_accepts_bounded_go_candidates() {
        let package = json!({
            "import_path": "example.test/app",
            "symbols": [
                {"name":"Validate", "source_path":"validate.go", "start_byte":0, "end_byte":1, "rewrite_candidate":{"rule_id":"GO-002", "target_name":"validate", "target_source":"pub fn validate(value: Int) -> Result<Int, ValidateError> { if value < 0 { return Err(ValidateError.ErrNegative(\"negative\")) } return Ok(value) } pub enum ValidateError { ErrNegative(String) }", "error_type":"ValidateError", "sentinel_name":"errNegative", "sentinel_tag":"ErrNegative", "sentinel_message":"negative", "error_operator":"<", "error_threshold":0}},
                {"name":"A", "source_path":"a.go", "start_byte":0, "end_byte":1, "rewrite_candidate":{"rule_id":"GO-008", "target_name":"a", "target_source":"pub fn a() -> Bool { return true }"}},
                {"name":"B", "source_path":"b.go", "start_byte":0, "end_byte":1, "rewrite_candidate":{"rule_id":"GO-009", "target_name":"b", "target_source":"pub fn b(value: Bool) -> Bool { return value }"}},
                {"name":"C", "source_path":"c.go", "start_byte":0, "end_byte":1, "rewrite_candidate":{"rule_id":"GO-010", "target_name":"c", "target_source":"pub fn c(left: Int, right: Int) -> Bool { return left < right }"}},
                {"name":"D", "source_path":"d.go", "start_byte":0, "end_byte":1, "rewrite_candidate":{"rule_id":"GO-011", "target_name":"d", "target_source":"pub fn d() -> Bool { return true }"}},
                {"name":"E", "source_path":"e.go", "start_byte":0, "end_byte":1, "rewrite_candidate":{"rule_id":"GO-012", "target_name":"e", "target_source":"pub fn e(value: Int) -> Int { return value }"}},
                {"name":"F", "source_path":"f.go", "start_byte":0, "end_byte":1, "rewrite_candidate":{"rule_id":"GO-013", "target_name":"f", "target_source":"pub fn f() -> Int { return -42 }"}}
            ]
        });
        let candidates = collect_deterministic_candidates(&package).expect("supported rules");
        assert_eq!(
            candidates
                .iter()
                .map(|candidate| candidate.rule_id.as_str())
                .collect::<Vec<_>>(),
            [
                "GO-008", "GO-009", "GO-010", "GO-011", "GO-012", "GO-013", "GO-002"
            ]
        );
    }

    #[test]
    fn go013_builds_one_expected_signed_integer_fixture() {
        let candidate = RewriteCandidate {
            source_path: "constant.go".to_owned(),
            source_start: 0,
            source_end: 1,
            symbol: "Minimum".to_owned(),
            rule_id: "GO-013".to_owned(),
            target_name: "minimum".to_owned(),
            target_source: "pub fn minimum() -> Int {\n    return -9223372036854775808\n}"
                .to_owned(),
            error: None,
        };

        let parameters = parse_target_parameters(&candidate).unwrap();
        let fixtures = build_verify_fixtures(&candidate, &parameters).unwrap();

        assert!(parameters.is_empty());
        assert_eq!(fixtures.len(), 1);
        assert!(fixtures[0].inputs.is_empty());
        assert_eq!(
            fixtures[0].expected_result,
            Some(FixtureResult::Int(i64::MIN))
        );
    }

    #[test]
    fn go002_boundary_matrix_covers_each_supported_comparison_operator() {
        for operator in ["<", "<=", ">", ">=", "==", "!="] {
            let candidate = RewriteCandidate {
                source_path: "validate.go".to_owned(),
                source_start: 0,
                source_end: 1,
                symbol: "Validate".to_owned(),
                rule_id: "GO-002".to_owned(),
                target_name: "validate".to_owned(),
                target_source: String::new(),
                error: Some(GoErrorMetadata {
                    error_type: "ValidateError".to_owned(),
                    sentinel_name: "errInvalid".to_owned(),
                    sentinel_tag: "ErrInvalid".to_owned(),
                    sentinel_message: "invalid".to_owned(),
                    operator: operator.to_owned(),
                    threshold: 0,
                }),
            };
            let fixtures = build_verify_fixtures(
                &candidate,
                &[VerifyParameter {
                    name: "value".to_owned(),
                    ty: "Int".to_owned(),
                }],
            )
            .unwrap();
            assert_eq!(fixtures.len(), 5, "operator {operator}");
            assert!(
                fixtures.iter().any(|fixture| {
                    matches!(
                        fixture.expected_result.as_ref(),
                        Some(FixtureResult::ErrorSentinel { .. })
                    )
                }),
                "operator {operator} must include an error case"
            );
            assert!(
                fixtures.iter().any(|fixture| {
                    matches!(
                        fixture.expected_result.as_ref(),
                        Some(FixtureResult::ErrorOk(_))
                    )
                }),
                "operator {operator} must include a success case"
            );
        }
    }

    #[test]
    fn go002_reports_sentinel_tag_and_message_mismatches() {
        let candidate = RewriteCandidate {
            source_path: "validate.go".to_owned(),
            source_start: 0,
            source_end: 1,
            symbol: "Validate".to_owned(),
            rule_id: "GO-002".to_owned(),
            target_name: "validate".to_owned(),
            target_source: String::new(),
            error: Some(GoErrorMetadata {
                error_type: "ValidateError".to_owned(),
                sentinel_name: "errInvalid".to_owned(),
                sentinel_tag: "ErrInvalid".to_owned(),
                sentinel_message: "invalid input".to_owned(),
                operator: "<".to_owned(),
                threshold: 0,
            }),
        };
        let expected = FixtureResult::ErrorSentinel {
            tag: "ErrInvalid".to_owned(),
            message: "invalid input".to_owned(),
            message_matches: true,
        };
        let fixtures = ["wrong-tag", "wrong-message"]
            .into_iter()
            .map(|id| VerifyFixture {
                id: id.to_owned(),
                inputs: vec!["-1".to_owned()],
                kind: "automatic",
                expected_result: Some(expected.clone()),
            })
            .collect::<Vec<_>>();
        let prepared = [PreparedVerifyCandidate {
            candidate,
            original_function: String::new(),
            fixtures,
        }];

        let report = build_verification_report(
            "example.test/validate",
            &"a".repeat(64),
            &prepared,
            "wrong-tag|err|ErrOther\ntrue\nwrong-message|err|ErrInvalid\nfalse\n",
            "wrong-tag|err|ErrInvalid\ntrue\nwrong-message|err|ErrInvalid\ntrue\n",
        )
        .unwrap();

        assert_eq!(report["status"], "fixture_failed");
        let cases = report["symbols"][0]["cases"].as_array().unwrap();
        assert_eq!(cases.len(), 2);
        assert_eq!(cases[0]["matched"], false);
        assert_eq!(cases[0]["source_result"]["tag"], "ErrOther");
        assert_eq!(cases[1]["matched"], false);
        assert_eq!(cases[1]["source_result"]["message_matches"], false);
        assert_eq!(cases[1]["target_result"]["message_matches"], true);
    }

    #[test]
    fn go002_custom_expected_errors_require_the_exact_sentinel() {
        let candidate = RewriteCandidate {
            source_path: "validate.go".to_owned(),
            source_start: 0,
            source_end: 1,
            symbol: "Validate".to_owned(),
            rule_id: "GO-002".to_owned(),
            target_name: "validate".to_owned(),
            target_source: String::new(),
            error: Some(GoErrorMetadata {
                error_type: "ValidateError".to_owned(),
                sentinel_name: "errInvalid".to_owned(),
                sentinel_tag: "ErrInvalid".to_owned(),
                sentinel_message: "invalid input".to_owned(),
                operator: "<".to_owned(),
                threshold: 0,
            }),
        };

        for expected in [
            json!({"kind": "error", "tag": "ErrOther", "message": "invalid input"}),
            json!({"kind": "error", "tag": "ErrInvalid", "message": "different message"}),
        ] {
            let error = parse_custom_go002_expected(&expected, &candidate).unwrap_err();
            assert!(error.contains("must match the candidate sentinel tag and message"));
        }
    }

    #[test]
    fn converted_source_is_formatted_before_utf8_ranges_are_recorded() {
        let candidates = [
            RewriteCandidate {
                source_path: "first.go".to_owned(),
                source_start: 0,
                source_end: 1,
                symbol: "First".to_owned(),
                rule_id: "GO-008".to_owned(),
                target_name: "first".to_owned(),
                target_source: "pub fn first( ) -> String {\nreturn \"café\"\n}".to_owned(),
                error: None,
            },
            RewriteCandidate {
                source_path: "second.go".to_owned(),
                source_start: 0,
                source_end: 1,
                symbol: "Second".to_owned(),
                rule_id: "GO-011".to_owned(),
                target_name: "second".to_owned(),
                target_source: "pub fn second( ) -> Bool { return true }".to_owned(),
                error: None,
            },
        ];

        let (source, ranges) = converted_target_source_and_ranges(&candidates).unwrap();
        assert_eq!(ranges.len(), 2);
        assert_eq!(ranges[0].start, 0);
        assert!(ranges[0].end < ranges[1].start);
        assert_eq!(ranges[1].start, ranges[0].end + 2);
        assert_eq!(ranges[1].end as usize, source.len() - 1);

        let first = &source[ranges[0].start as usize..ranges[0].end as usize];
        let second = &source[ranges[1].start as usize..ranges[1].end as usize];
        let expected_first = scatto_fmt::format(&candidates[0].target_source).unwrap();
        let expected_second = scatto_fmt::format(&candidates[1].target_source).unwrap();
        assert_eq!(first, expected_first.trim_end_matches('\n'));
        assert_eq!(second, expected_second.trim_end_matches('\n'));
        assert!(first.contains("    return \"café\""));
        assert_eq!(scatto_fmt::format(&source).unwrap(), source);
    }

    #[test]
    fn rewrite_verify_fixture_matrices_cover_supported_rules_and_report_mismatches() {
        let go008 = RewriteCandidate {
            source_path: "adult.go".to_owned(),
            source_start: 0,
            source_end: 1,
            symbol: "IsAdult".to_owned(),
            rule_id: "GO-008".to_owned(),
            target_name: "is_adult".to_owned(),
            target_source: "pub fn is_adult(age: Int) -> Bool {\n    return age >= 18\n}"
                .to_owned(),
            error: None,
        };
        let go009 = RewriteCandidate {
            source_path: "flags.go".to_owned(),
            source_start: 0,
            source_end: 1,
            symbol: "Both".to_owned(),
            rule_id: "GO-009".to_owned(),
            target_name: "both".to_owned(),
            target_source:
                "pub fn both(left: Bool, right: Bool) -> Bool {\n    return left && right\n}"
                    .to_owned(),
            error: None,
        };
        let go010 = RewriteCandidate {
            source_path: "compare.go".to_owned(),
            source_start: 0,
            source_end: 1,
            symbol: "Less".to_owned(),
            rule_id: "GO-010".to_owned(),
            target_name: "less".to_owned(),
            target_source:
                "pub fn less(left: Int, right: Int) -> Bool {\n    return left < right\n}"
                    .to_owned(),
            error: None,
        };
        let go008_parameters = parse_target_parameters(&go008).unwrap();
        let go009_parameters = parse_target_parameters(&go009).unwrap();
        let go010_parameters = parse_target_parameters(&go010).unwrap();
        let go008_fixtures = build_verify_fixtures(&go008, &go008_parameters).unwrap();
        let go009_fixtures = build_verify_fixtures(&go009, &go009_parameters).unwrap();
        let go010_fixtures = build_verify_fixtures(&go010, &go010_parameters).unwrap();
        assert_eq!(go008_fixtures.len(), 8);
        assert_eq!(go009_fixtures.len(), 4);
        assert_eq!(go010_fixtures.len(), 25);

        let go011 = RewriteCandidate {
            source_path: "constant.go".to_owned(),
            source_start: 0,
            source_end: 1,
            symbol: "AlwaysReady".to_owned(),
            rule_id: "GO-011".to_owned(),
            target_name: "always_ready".to_owned(),
            target_source: "pub fn always_ready() -> Bool {\n    return true\n}".to_owned(),
            error: None,
        };
        let go011_parameters = parse_target_parameters(&go011).unwrap();
        let go011_fixtures = build_verify_fixtures(&go011, &go011_parameters).unwrap();
        assert_eq!(go011_fixtures.len(), 1);
        assert!(go011_fixtures[0].inputs.is_empty());

        let go012 = RewriteCandidate {
            source_path: "identity.go".to_owned(),
            source_start: 0,
            source_end: 1,
            symbol: "Identity".to_owned(),
            rule_id: "GO-012".to_owned(),
            target_name: "identity".to_owned(),
            target_source: "pub fn identity(value: Int) -> Int {\n    return value\n}".to_owned(),
            error: None,
        };
        let go012_parameters = parse_target_parameters(&go012).unwrap();
        let go012_fixtures = build_verify_fixtures(&go012, &go012_parameters).unwrap();
        assert_eq!(go012_fixtures.len(), 5);
        assert_eq!(go012_fixtures[0].inputs, [i64::MIN.to_string()]);
        assert_eq!(
            go012_fixtures[0].expected_result,
            Some(FixtureResult::Int(i64::MIN))
        );

        let prepared = [PreparedVerifyCandidate {
            candidate: go010,
            original_function: "func Less(left, right int64) bool { return left < right }"
                .to_owned(),
            fixtures: vec![VerifyFixture {
                id: "go-010-less-0000".to_owned(),
                inputs: vec!["0".to_owned(), "1".to_owned()],
                kind: "automatic",
                expected_result: None,
            }],
        }];
        let report = build_verification_report(
            "example.test/app",
            &"a".repeat(64),
            &prepared,
            "go-010-less-0000=true\n",
            "go-010-less-0000=false\n",
        )
        .unwrap();
        assert_eq!(report["status"], "fixture_failed");
        assert_eq!(report["symbols"][0]["status"], "fixture_failed");
        assert_eq!(report["symbols"][0]["cases"][0]["matched"], false);

        let identity_fixtures = vec![PreparedVerifyCandidate {
            candidate: go012,
            original_function: "func Identity(value int64) int64 { return value }".to_owned(),
            fixtures: vec![go012_fixtures[0].clone()],
        }];
        let int_report = build_verification_report(
            "example.test/app",
            &"b".repeat(64),
            &identity_fixtures,
            &format!("{}={}\n", go012_fixtures[0].id, i64::MIN),
            &format!("{}\n", i64::MIN),
        )
        .unwrap();
        assert_eq!(int_report["status"], "fixture_passed");
        assert_eq!(
            int_report["symbols"][0]["cases"][0]["source_result"],
            i64::MIN
        );
        assert_eq!(
            int_report["symbols"][0]["cases"][0]["target_result"],
            i64::MIN
        );
        assert_eq!(
            int_report["symbols"][0]["cases"][0]["expected_result"],
            i64::MIN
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
            error: None,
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
        assert_eq!(report["schema"], 2);
        assert_eq!(report["type_checked"], true);
        assert_eq!(report["equivalence"], "unverified");
        assert_eq!(report["source_modified"], false);
        assert_eq!(report["copied_license_files"][0], "LICENSE");
        assert_eq!(report["skipped_symbols"][0]["symbol"], "Add");
        let target_source = fs::read(stage.join("src/converted.sctt")).unwrap();
        let start = report["converted_symbols"][0]["target_start_byte"]
            .as_u64()
            .unwrap() as usize;
        let end = report["converted_symbols"][0]["target_end_byte"]
            .as_u64()
            .unwrap() as usize;
        assert_eq!(start, 0);
        assert_eq!(end, target_source.len() - 1);
        assert_eq!(
            &target_source[start..end],
            b"pub fn is_adult(age: Int) -> Bool {\n    return age >= 18\n}"
        );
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
