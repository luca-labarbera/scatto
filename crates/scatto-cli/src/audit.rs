use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use scatto_build::{Manifest, registry_root, validate_locked_adapter};
use scatto_effects::Capability;
use scatto_package::{
    LOCK_FILE_NAME, LockedPackage, Lockfile, PackageCache, PackageError, Registry,
    default_package_cache_root,
};
use serde_json::{Value, json};

use crate::EXIT_DIAGNOSTIC;

const SCHEMA_VERSION: u32 = 1;
const RULE_VERSION: u32 = 2;
const PINNED_ADAPTER_INTEGRITY: &str = "pinned_adapter_integrity";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Severity {
    Medium,
    High,
}

impl Severity {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Medium => "medium",
            Self::High => "high",
        }
    }

    const fn fails_normal_audit(self) -> bool {
        matches!(self, Self::High)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Overall {
    Pass,
    Warning,
    Fail,
}

impl Overall {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Warning => "warning",
            Self::Fail => "fail",
        }
    }
}

#[derive(Debug)]
struct Finding {
    rule: &'static str,
    severity: Severity,
    source: &'static str,
    subject: Option<String>,
    summary: String,
    evidence: String,
    remediation: String,
}

impl Finding {
    fn new(
        rule: &'static str,
        severity: Severity,
        source: &'static str,
        summary: impl Into<String>,
        evidence: impl Into<String>,
        remediation: impl Into<String>,
    ) -> Self {
        Self {
            rule,
            severity,
            source,
            subject: None,
            summary: summary.into(),
            evidence: evidence.into(),
            remediation: remediation.into(),
        }
    }

    fn subject(mut self, subject: impl Into<String>) -> Self {
        self.subject = Some(subject.into());
        self
    }
}

#[derive(Debug)]
struct CoverageGap {
    area: &'static str,
    reason: &'static str,
}

const COVERAGE_GAPS: &[CoverageGap] = &[
    CoverageGap {
        area: "advisories",
        reason: "X1.1 has no signed advisory snapshot or refresh protocol.",
    },
    CoverageGap {
        area: "licenses",
        reason: "License inventory is not implemented.",
    },
    CoverageGap {
        area: "native_adapters",
        reason: "Native adapter approval, publisher trust and revocation are outside the local audit.",
    },
    CoverageGap {
        area: "effects",
        reason: "Declared-versus-used effect auditing is outside the X1.1 slice.",
    },
    CoverageGap {
        area: "network_policy",
        reason: "Network endpoint path policy is not implemented.",
    },
    CoverageGap {
        area: "secrets",
        reason: "Opt-in source secret scanning is not implemented.",
    },
];

#[derive(Debug)]
enum AdapterCoverage {
    NotApplicable,
    Checked,
    Incomplete,
}

#[derive(Debug)]
struct Report {
    strict: bool,
    findings: Vec<Finding>,
    adapter_coverage: AdapterCoverage,
}

impl Report {
    fn overall(&self) -> Overall {
        if self.strict && (!self.findings.is_empty() || !COVERAGE_GAPS.is_empty()) {
            return Overall::Fail;
        }
        if self
            .findings
            .iter()
            .any(|finding| finding.severity.fails_normal_audit())
        {
            return Overall::Fail;
        }
        if self.findings.is_empty() {
            Overall::Pass
        } else {
            Overall::Warning
        }
    }

    fn to_json(&self) -> Value {
        let findings = self
            .findings
            .iter()
            .map(|finding| {
                json!({
                    "rule": finding.rule,
                    "severity": finding.severity.as_str(),
                    "source": finding.source,
                    "subject": finding.subject,
                    "summary": finding.summary,
                    "evidence": finding.evidence,
                    "remediation": finding.remediation,
                })
            })
            .collect::<Vec<_>>();
        let mut performed = vec![
            "manifest",
            "lock",
            "local_registry_hashes",
            "package_cache",
            "filesystem_permissions",
        ];
        let mut not_performed = COVERAGE_GAPS
            .iter()
            .map(|gap| {
                json!({
                    "area": gap.area,
                    "reason": gap.reason,
                })
            })
            .collect::<Vec<_>>();
        match self.adapter_coverage {
            AdapterCoverage::NotApplicable => {}
            AdapterCoverage::Checked => performed.push(PINNED_ADAPTER_INTEGRITY),
            AdapterCoverage::Incomplete => not_performed.push(json!({
                "area": PINNED_ADAPTER_INTEGRITY,
                "reason": "The project needs a readable lock and verified cache entries for all pinned adapters.",
            })),
        }
        json!({
            "schema_version": SCHEMA_VERSION,
            "rule_version": RULE_VERSION,
            "offline": true,
            "strict": self.strict,
            "overall": self.overall().as_str(),
            "findings": findings,
            "coverage": {
                "status": "incomplete",
                "performed": performed,
                "not_performed": not_performed,
            },
        })
    }

    fn write_human(&self, output: &mut impl Write) -> io::Result<()> {
        writeln!(
            output,
            "audit: {} ({} finding{}; coverage incomplete)",
            self.overall().as_str(),
            self.findings.len(),
            if self.findings.len() == 1 { "" } else { "s" }
        )?;
        for finding in &self.findings {
            let subject = finding
                .subject
                .as_deref()
                .map(|subject| format!(" [{subject}]"))
                .unwrap_or_default();
            writeln!(
                output,
                "{:<6} {}{}: {}",
                finding.severity.as_str(),
                finding.rule,
                subject,
                finding.summary
            )?;
            writeln!(output, "       evidence: {}", finding.evidence)?;
            writeln!(output, "       remediation: {}", finding.remediation)?;
        }
        Ok(())
    }
}

pub(crate) fn run(
    root: &Path,
    manifest: &Manifest,
    strict: bool,
    json_output: bool,
    output: &mut impl Write,
) -> io::Result<u8> {
    let report = inspect(root, manifest, strict);
    if json_output {
        writeln!(output, "{}", report.to_json())?;
    } else {
        report.write_human(output)?;
    }
    Ok(if report.overall() == Overall::Fail {
        EXIT_DIAGNOSTIC
    } else {
        0
    })
}

pub(crate) fn inspect_json(root: &Path, manifest: &Manifest, strict: bool) -> Value {
    inspect(root, manifest, strict).to_json()
}

fn inspect(root: &Path, manifest: &Manifest, strict: bool) -> Report {
    let mut findings = Vec::new();
    let lock = inspect_lock(root, manifest, &mut findings);
    let adapter_coverage = match &lock {
        Some(lock) => {
            inspect_registry(root, lock, &mut findings);
            let checked = inspect_cache(root, lock, &mut findings);
            match lock.adapters().len() {
                0 => AdapterCoverage::NotApplicable,
                count if count == checked => AdapterCoverage::Checked,
                _ => AdapterCoverage::Incomplete,
            }
        }
        None if manifest.dependencies().is_empty() => AdapterCoverage::NotApplicable,
        None => AdapterCoverage::Incomplete,
    };
    inspect_permissions(root, manifest, &mut findings);
    Report {
        strict,
        findings,
        adapter_coverage,
    }
}

fn inspect_lock(root: &Path, manifest: &Manifest, findings: &mut Vec<Finding>) -> Option<Lockfile> {
    let path = root.join(LOCK_FILE_NAME);
    let exists = match fs::symlink_metadata(&path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || !metadata.is_file() {
                findings.push(Finding::new(
                    "lock.invalid",
                    Severity::High,
                    "filesystem",
                    "scatto.lock is not a regular file",
                    display_path(&path, root),
                    "Replace scatto.lock with a canonical lock file produced by `scatto update`.",
                ));
                return None;
            }
            true
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => {
            findings.push(Finding::new(
                "lock.unreadable",
                Severity::Medium,
                "filesystem",
                "scatto.lock cannot be inspected",
                sanitize(error.to_string(), root),
                "Check filesystem access before running the audit again.",
            ));
            return None;
        }
    };
    if !exists {
        if !manifest.dependencies().is_empty() {
            findings.push(Finding::new(
                "lock.missing",
                Severity::High,
                "manifest",
                "Dependencies are declared without a lock file",
                format!(
                    "{} direct dependencies; scatto.lock is missing",
                    manifest.dependencies().len()
                ),
                "Run `scatto update` and review the resulting lock file.",
            ));
        }
        return None;
    }
    let lock = match Lockfile::load(root) {
        Ok(lock) => lock,
        Err(error) => {
            findings.push(Finding::new(
                "lock.parse",
                Severity::High,
                "lock",
                "scatto.lock is invalid",
                sanitize(error.to_string(), root),
                "Regenerate the lock with `scatto update` from a reviewed manifest.",
            ));
            return None;
        }
    };
    if let Err(error) = lock.matches_manifest(manifest.dependencies()) {
        findings.push(Finding::new(
            "lock.stale",
            Severity::High,
            "lock",
            "scatto.lock does not match scatto.toml",
            sanitize(error.to_string(), root),
            "Run `scatto update`, inspect the dependency diff, then rerun the audit.",
        ));
    }
    Some(lock)
}

fn inspect_registry(root: &Path, lock: &Lockfile, findings: &mut Vec<Finding>) {
    if lock.is_empty() {
        return;
    }
    let registry = match Registry::open(registry_root()) {
        Ok(registry) => registry,
        Err(error) => {
            findings.push(Finding::new(
                "registry.unavailable",
                Severity::Medium,
                "local_registry",
                "Local registry metadata cannot be verified",
                format!(
                    "{} packages; {}",
                    lock.packages().len(),
                    sanitize(error.to_string(), root)
                ),
                "Restore the local registry snapshot or set SCATTO_REGISTRY to the reviewed snapshot.",
            ));
            return;
        }
    };
    for locked in lock.packages() {
        audit_registry_package(root, &registry, locked, findings);
    }
}

fn audit_registry_package(
    root: &Path,
    registry: &Registry,
    locked: &LockedPackage,
    findings: &mut Vec<Finding>,
) {
    let subject = package_subject(locked);
    let Some(candidate) = registry.package(locked.package(), locked.version()) else {
        findings.push(
            Finding::new(
                "registry.package_missing",
                Severity::High,
                "local_registry",
                "Locked package is absent from the local registry",
                format!("no exact candidate for {subject}"),
                "Restore the matching registry snapshot or regenerate the lock explicitly.",
            )
            .subject(subject),
        );
        return;
    };
    if candidate.sha256() != locked.archive_sha256() {
        findings.push(
            Finding::new(
                "registry.lock_hash_mismatch",
                Severity::High,
                "local_registry",
                "Registry index hash differs from the lock",
                format!(
                    "lock {}; registry {}",
                    short_hash(locked.archive_sha256()),
                    short_hash(candidate.sha256())
                ),
                "Regenerate the lock only after reviewing the registry change.",
            )
            .subject(subject.clone()),
        );
    }
    if let Err(error) = registry.verify_archive(candidate) {
        let (rule, summary, remediation) = match &error {
            PackageError::UnsafeArchive(_) => (
                "registry.archive_unsafe",
                "Registry archive failed structural safety validation",
                "Replace the archive with a reviewed package built from trusted sources.",
            ),
            PackageError::ArchiveChecksumMismatch { .. } => (
                "registry.archive_hash_mismatch",
                "Registry archive bytes do not match the declared SHA-256",
                "Restore the immutable archive or publish a new reviewed version.",
            ),
            PackageError::Io { source, .. } if source.kind() == io::ErrorKind::NotFound => (
                "registry.archive_missing",
                "Registry archive is missing",
                "Restore the local registry archives before rerunning the audit.",
            ),
            _ => (
                "registry.archive_unreadable",
                "Registry archive cannot be verified",
                "Repair registry access and rerun the audit.",
            ),
        };
        findings.push(
            Finding::new(
                rule,
                Severity::High,
                "local_registry",
                summary,
                sanitize(error.to_string(), root),
                remediation,
            )
            .subject(subject),
        );
    }
}

fn inspect_cache(root: &Path, lock: &Lockfile, findings: &mut Vec<Finding>) -> usize {
    if lock.is_empty() {
        return 0;
    }
    let cache = match PackageCache::open_read_only(default_package_cache_root()) {
        Ok(cache) => cache,
        Err(error) => {
            findings.push(Finding::new(
                "cache.unavailable",
                Severity::Medium,
                "package_cache",
                "Installed package cache cannot be verified",
                format!(
                    "{} packages; {}",
                    lock.packages().len(),
                    sanitize(error.to_string(), root)
                ),
                "Run `scatto fetch` before relying on cached package integrity.",
            ));
            return 0;
        }
    };
    let mut checked_adapters = 0;
    for locked in lock.packages() {
        let subject = package_subject(locked);
        let installed = match cache.inspect_locked(locked) {
            Ok(installed) => installed,
            Err(error) => {
                let (rule, severity, summary, remediation) = match &error {
                    PackageError::PackageNotFetched { .. } => (
                        "cache.package_missing",
                        Severity::Medium,
                        "Locked package is not installed in the verified cache",
                        "Run `scatto fetch`; this audit remains incomplete until the package is present.",
                    ),
                    PackageError::CacheCorrupt { .. }
                    | PackageError::UnsafeArchive(_)
                    | PackageError::ArchiveChecksumMismatch { .. } => (
                        "cache.corrupt",
                        Severity::High,
                        "Cached package integrity verification failed",
                        "Remove the corrupt cache entry through the supported fetch/cache workflow, then fetch it again.",
                    ),
                    _ => (
                        "cache.unreadable",
                        Severity::Medium,
                        "Cached package cannot be inspected",
                        "Repair cache access and rerun the audit.",
                    ),
                };
                findings.push(
                    Finding::new(
                        rule,
                        severity,
                        "package_cache",
                        summary,
                        sanitize(error.to_string(), root),
                        remediation,
                    )
                    .subject(subject),
                );
                continue;
            }
        };
        let Some(adapter) = lock
            .adapters()
            .iter()
            .find(|adapter| &adapter.package == locked.package())
        else {
            continue;
        };
        checked_adapters += 1;
        if let Err(error) =
            validate_locked_adapter(adapter, installed.root(), adapter.target.as_str())
        {
            findings.push(
                Finding::new(
                    "native_adapter.invalid",
                    Severity::High,
                    "package_cache",
                    "Pinned adapter failed integrity verification",
                    sanitize(error.to_string(), root),
                    "Review the lock entry and pin a verified package version with matching adapter metadata.",
                )
                .subject(subject),
            );
        }
    }
    checked_adapters
}

fn inspect_permissions(root: &Path, manifest: &Manifest, findings: &mut Vec<Finding>) {
    for capability in [Capability::FileRead, Capability::FileWrite] {
        for value in manifest.permissions().values(capability) {
            inspect_permission_root(root, capability, value, findings);
        }
    }
}

fn inspect_permission_root(
    root: &Path,
    capability: Capability,
    value: &str,
    findings: &mut Vec<Finding>,
) {
    let candidate = root.join(value);
    let canonical = match fs::canonicalize(&candidate) {
        Ok(path) => path,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            findings.push(
                Finding::new(
                    if capability == Capability::FileWrite {
                        "permissions.write_root_missing"
                    } else {
                        "permissions.read_root_missing"
                    },
                    if capability == Capability::FileWrite {
                        Severity::High
                    } else {
                        Severity::Medium
                    },
                    "manifest",
                    "Filesystem permission root does not exist",
                    format!("{} = {value}", capability.name()),
                    "Create the intended root or remove the unused permission request.",
                )
                .subject(value),
            );
            return;
        }
        Err(error) => {
            findings.push(
                Finding::new(
                    "permissions.root_unreadable",
                    Severity::Medium,
                    "filesystem",
                    "Filesystem permission root cannot be resolved",
                    format!("{} = {value}; {error}", capability.name()),
                    "Check filesystem access and symlink state, then rerun the audit.",
                )
                .subject(value),
            );
            return;
        }
    };
    if !canonical.starts_with(root) {
        findings.push(
            Finding::new(
                "permissions.root_escape",
                Severity::High,
                "manifest",
                "Filesystem permission root resolves outside the project",
                format!("{} = {value}", capability.name()),
                "Replace the symlink or permission value with a real path below the project.",
            )
            .subject(value),
        );
        return;
    }
    if canonical == root {
        findings.push(
            Finding::new(
                "permissions.project_root",
                Severity::High,
                "manifest",
                "Filesystem permission root grants the entire project",
                format!("{} = {value}", capability.name()),
                "Request only the specific data or output directory needed by the program.",
            )
            .subject(value),
        );
        return;
    }
    if capability == Capability::FileWrite {
        if !canonical.is_dir() {
            findings.push(
                Finding::new(
                    "permissions.write_root_not_directory",
                    Severity::High,
                    "manifest",
                    "Filesystem write root is not a directory",
                    format!("filesystem_write = {value}"),
                    "Use an existing output directory and keep write access scoped there.",
                )
                .subject(value),
            );
        } else if canonical.starts_with(root.join("src"))
            || canonical.starts_with(root.join(".scatto"))
        {
            findings.push(
                Finding::new(
                    "permissions.write_root_sensitive",
                    Severity::High,
                    "manifest",
                    "Filesystem write root includes compiler-managed project state",
                    format!("filesystem_write = {value}"),
                    "Write only to a dedicated output directory outside `src` and `.scatto`.",
                )
                .subject(value),
            );
        }
    }
}

fn package_subject(package: &LockedPackage) -> String {
    format!("{}@{}", package.package(), package.version())
}

fn short_hash(hash: &str) -> &str {
    hash.get(..12).unwrap_or(hash)
}

fn display_path(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .map(PathBuf::from)
        .unwrap_or_else(|_| path.to_path_buf())
        .display()
        .to_string()
}

fn sanitize(message: String, root: &Path) -> String {
    let mut message = message.replace(root.to_string_lossy().as_ref(), "<project>");
    if let Some(home) = std::env::var_os("SCATTO_HOME") {
        message = message.replace(
            PathBuf::from(home).to_string_lossy().as_ref(),
            "<scatto-home>",
        );
    }
    message
}
