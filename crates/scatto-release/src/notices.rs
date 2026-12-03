use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::Serialize;

use crate::ReleaseError;
use crate::sbom::{CargoMetadata, CargoPackage, is_spdx_expression};

pub(crate) const NOTICES_FILE_NAME: &str = "THIRD_PARTY_NOTICES.md";
pub(crate) const LICENSE_DIR: &str = "L";
pub(crate) const NOTICE_DIR: &str = "N";

const NOASSERTION: &str = "NOASSERTION";
const MAX_PREAMBLE_BYTES: u64 = 1024 * 1024;
const MAX_BUNDLED_FILE_BYTES: u64 = 512 * 1024;
const MAX_BUNDLED_FILES: usize = 2048;
const MAX_BUNDLED_BYTES: u64 = 32 * 1024 * 1024;
const VENDORED_PSL_PACKAGE: &str = "public-suffix-list";
const VENDORED_PSL_LICENSE_FILE: &str = "MPL-2.0.txt";
const VENDORED_PSL_NOTE: &str = "Vendored Mozilla Public Suffix List asset; its own file header and the pinned provenance record both state MPL-2.0. No independent NOTICE/COPYRIGHT file exists in the vendored source.";

#[derive(Debug)]
pub(crate) struct GeneratedNotices {
    pub bytes: Vec<u8>,
    pub packages: usize,
    pub resolved: usize,
    pub unresolved: Vec<UnresolvedNotice>,
    pub license_texts: Vec<BundledFile>,
    pub notice_files: Vec<BundledFile>,
    pub bundled_bytes: u64,
}

pub(crate) fn require_complete_for_roots(
    generated: &GeneratedNotices,
    metadata: &crate::sbom::CargoMetadata,
    root: &str,
) -> Result<(), ReleaseError> {
    let roots = metadata
        .packages
        .iter()
        .filter(|package| package.name == root && package.source.is_none())
        .map(|package| package.id.as_str())
        .collect::<Vec<_>>();
    let [root_id] = roots.as_slice() else {
        return Err(ReleaseError::new(format!(
            "SQLite release root {root} is missing or ambiguous in Cargo metadata"
        )));
    };
    let packages = metadata
        .packages
        .iter()
        .map(|package| (package.id.as_str(), package))
        .collect::<BTreeMap<_, _>>();
    let nodes = metadata
        .resolve
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node))
        .collect::<BTreeMap<_, _>>();
    let mut pending = vec![*root_id];
    let mut visited = BTreeSet::new();
    while let Some(id) = pending.pop() {
        if !visited.insert(id) {
            continue;
        }
        if let Some(node) = nodes.get(id) {
            pending.extend(node.deps.iter().map(|dep| dep.pkg.as_str()));
        }
    }
    let required = visited
        .into_iter()
        .filter_map(|id| packages.get(id))
        .filter(|package| package.source.is_some())
        .map(|package| format!("{}@{}", package.name, package.version))
        .collect::<BTreeSet<_>>();
    let unresolved = generated
        .unresolved
        .iter()
        .filter(|entry| required.contains(&entry.package))
        .filter_map(|entry| {
            let blocking = entry
                .reason
                .split("; ")
                .filter(|reason| *reason != "missing-notice-file")
                .collect::<Vec<_>>();
            (!blocking.is_empty()).then(|| format!("{} ({})", entry.package, blocking.join("; ")))
        })
        .collect::<Vec<_>>();
    if !unresolved.is_empty() {
        return Err(ReleaseError::new(format!(
            "SQLite adapter dependency notices are incomplete; refusing to package it: {}",
            unresolved.join(", ")
        )));
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct UnresolvedNotice {
    pub package: String,
    pub reason: String,
}

#[derive(Debug)]
pub(crate) struct BundledFile {
    pub path: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone)]
struct BundledRef {
    path: String,
    original: String,
    sha256: String,
}

struct PackageNotice {
    package: String,
    declared: String,
    source: String,
    license_files: Vec<BundledRef>,
    notice_files: Vec<BundledRef>,
    note: Option<String>,
    failures: Vec<&'static str>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AssetKind {
    License,
    Notice,
}

#[derive(Clone, Copy)]
enum Failure {
    Unsafe,
    NotRegular,
    TooLarge,
    Unreadable,
    Missing,
    Ambiguous,
    Budget,
}

enum LookupError {
    NotFound,
    Unsafe,
    NotRegular,
    TooLarge,
    Unreadable,
}

impl AssetKind {
    fn directory(self) -> &'static str {
        match self {
            AssetKind::License => LICENSE_DIR,
            AssetKind::Notice => NOTICE_DIR,
        }
    }

    fn matches(self, name: &str) -> bool {
        let folded = name.to_ascii_lowercase();
        match self {
            AssetKind::License => {
                folded.starts_with("license")
                    || folded.starts_with("licence")
                    || folded.starts_with("copying")
                    || folded.starts_with("unlicense")
            }
            AssetKind::Notice => folded.starts_with("notice") || folded.starts_with("copyright"),
        }
    }

    fn reason(self, failure: Failure) -> &'static str {
        match (self, failure) {
            (AssetKind::License, Failure::Unsafe) => "unsafe-license-path",
            (AssetKind::License, Failure::NotRegular) => "license-path-not-regular",
            (AssetKind::License, Failure::TooLarge) => "license-text-too-large",
            (AssetKind::License, Failure::Unreadable) => "license-text-unreadable",
            (AssetKind::License, Failure::Missing) => "missing-license-text",
            (AssetKind::License, Failure::Ambiguous) => "ambiguous-license-filenames",
            (AssetKind::License, Failure::Budget) => "bundle-budget-exceeded",
            (AssetKind::Notice, Failure::Unsafe) => "unsafe-notice-path",
            (AssetKind::Notice, Failure::NotRegular) => "notice-path-not-regular",
            (AssetKind::Notice, Failure::TooLarge) => "notice-file-too-large",
            (AssetKind::Notice, Failure::Unreadable) => "notice-file-unreadable",
            (AssetKind::Notice, Failure::Missing) => "missing-notice-file",
            (AssetKind::Notice, Failure::Ambiguous) => "ambiguous-notice-filenames",
            (AssetKind::Notice, Failure::Budget) => "bundle-budget-exceeded",
        }
    }
}

pub(crate) fn generate(
    metadata: &CargoMetadata,
    source_root: &Path,
    target: &str,
    product_version: &str,
    source_commit: &str,
) -> Result<GeneratedNotices, ReleaseError> {
    let preamble = read_preamble(&source_root.join(NOTICES_FILE_NAME))?;

    let mut third_party = metadata
        .packages
        .iter()
        .filter(|package| package.source.is_some())
        .collect::<Vec<_>>();
    third_party.sort_by(|left, right| {
        (
            left.name.as_str(),
            left.version.as_str(),
            left.source.as_deref().unwrap_or(""),
        )
            .cmp(&(
                right.name.as_str(),
                right.version.as_str(),
                right.source.as_deref().unwrap_or(""),
            ))
    });

    let mut license_store = AssetStore::new();
    let mut notice_store = AssetStore::new();
    let mut short_paths = BTreeMap::<String, String>::new();
    let mut bundled_bytes = 0u64;
    let mut packages = Vec::with_capacity(third_party.len());
    let mut unresolved = Vec::new();
    let mut resolved = 0usize;

    for package in third_party {
        let package_id = format!("{}@{}", package.name, package.version);
        let Some(root) = package_root(package) else {
            unresolved.push(UnresolvedNotice {
                package: package_id.clone(),
                reason: "missing-package-source".to_owned(),
            });
            packages.push(PackageNotice {
                package: package_id,
                declared: declared_license(package),
                source: package.source.clone().unwrap_or_default(),
                license_files: Vec::new(),
                notice_files: Vec::new(),
                note: None,
                failures: vec!["missing-package-source"],
            });
            continue;
        };

        let mut failures = Vec::new();
        let mut note: Option<String> = None;
        let license_files =
            match resolve_files(&root, package.license_file.as_deref(), AssetKind::License) {
                Ok(resolved) => {
                    note = resolved.note.map(str::to_owned);
                    let existing = license_store.len() + notice_store.len();
                    match bundle_files(
                        resolved.files,
                        AssetKind::License,
                        &mut license_store,
                        &mut short_paths,
                        existing,
                        &mut bundled_bytes,
                    ) {
                        Ok(paths) => paths,
                        Err(BundleFailure::Budget) => {
                            failures.push(AssetKind::License.reason(Failure::Budget));
                            Vec::new()
                        }
                        Err(BundleFailure::Collision(message)) => {
                            return Err(ReleaseError::new(message));
                        }
                    }
                }
                Err(reason) => {
                    failures.push(reason);
                    Vec::new()
                }
            };
        let notice_files = match resolve_files(&root, None, AssetKind::Notice) {
            Ok(resolved) => {
                let existing = license_store.len() + notice_store.len();
                match bundle_files(
                    resolved.files,
                    AssetKind::Notice,
                    &mut notice_store,
                    &mut short_paths,
                    existing,
                    &mut bundled_bytes,
                ) {
                    Ok(paths) => paths,
                    Err(BundleFailure::Budget) => {
                        failures.push(AssetKind::Notice.reason(Failure::Budget));
                        Vec::new()
                    }
                    Err(BundleFailure::Collision(message)) => {
                        return Err(ReleaseError::new(message));
                    }
                }
            }
            Err(reason) => {
                failures.push(reason);
                Vec::new()
            }
        };
        if failures.is_empty() {
            resolved += 1;
        } else {
            unresolved.push(UnresolvedNotice {
                package: package_id.clone(),
                reason: failures.join("; "),
            });
        }
        packages.push(PackageNotice {
            package: package_id,
            declared: declared_license(package),
            source: package.source.clone().unwrap_or_default(),
            license_files,
            notice_files,
            note,
            failures,
        });
    }

    if let Some(asset) = crate::sbom::read_public_suffix_list(source_root)? {
        let package_id = format!("{VENDORED_PSL_PACKAGE}@{}", asset.commit);
        let mut failures = Vec::new();
        let license_files = {
            let existing = license_store.len() + notice_store.len();
            match bundle_files(
                vec![(
                    VENDORED_PSL_LICENSE_FILE.to_owned(),
                    asset.license_text.clone(),
                )],
                AssetKind::License,
                &mut license_store,
                &mut short_paths,
                existing,
                &mut bundled_bytes,
            ) {
                Ok(paths) => paths,
                Err(BundleFailure::Budget) => {
                    failures.push(AssetKind::License.reason(Failure::Budget));
                    Vec::new()
                }
                Err(BundleFailure::Collision(message)) => {
                    return Err(ReleaseError::new(message));
                }
            }
        };
        failures.push(AssetKind::Notice.reason(Failure::Missing));
        unresolved.push(UnresolvedNotice {
            package: package_id.clone(),
            reason: failures.join("; "),
        });
        packages.push(PackageNotice {
            package: package_id,
            declared: "MPL-2.0".to_owned(),
            source: format!("{} ({})", asset.source, asset.path),
            license_files,
            notice_files: Vec::new(),
            note: Some(format!(
                "{VENDORED_PSL_NOTE} Asset path {}, SHA-256 {}; license text SHA-256 {}. The \
                 official unmodified MPL-2.0 terms are bundled as license text; the PSL data \
                 asset itself is embedded in the optional adapter binary and is not re-emitted \
                 as a second archive file.",
                asset.path, asset.sha256, asset.license_sha256
            )),
            failures,
        });
    }

    let license_texts = bundled_entries(license_store);
    let notice_files = bundled_entries(notice_store);
    let markdown = render_markdown(
        &preamble,
        &NoticeReport {
            target,
            product_version,
            source_commit,
            packages: &packages,
            unresolved: &unresolved,
            resolved,
            license_texts: license_texts.len(),
            notice_files: notice_files.len(),
            bundled_bytes,
        },
    );

    Ok(GeneratedNotices {
        bytes: markdown.into_bytes(),
        packages: packages.len(),
        resolved,
        unresolved,
        license_texts,
        notice_files,
        bundled_bytes,
    })
}

fn package_root(package: &CargoPackage) -> Option<PathBuf> {
    let manifest = Path::new(&package.manifest_path);
    let root = fs::canonicalize(manifest.parent()?).ok()?;
    root.is_dir().then_some(root)
}

fn read_preamble(path: &Path) -> Result<String, ReleaseError> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| ReleaseError::io("inspect third-party notice preamble", path, error))?;
    if !metadata.file_type().is_file() {
        return Err(ReleaseError::new(format!(
            "third-party notice preamble must be a regular file: {}",
            path.display()
        )));
    }
    if metadata.len() > MAX_PREAMBLE_BYTES {
        return Err(ReleaseError::new(format!(
            "third-party notice preamble exceeds {MAX_PREAMBLE_BYTES} bytes: {}",
            path.display()
        )));
    }
    fs::read_to_string(path)
        .map_err(|error| ReleaseError::io("read third-party notice preamble", path, error))
}

struct ResolvedFiles {
    files: Vec<(String, Vec<u8>)>,
    note: Option<&'static str>,
}

fn resolve_files(
    package_root: &Path,
    declared: Option<&str>,
    kind: AssetKind,
) -> Result<ResolvedFiles, &'static str> {
    let mut note = None;
    let mut files = match declared {
        Some(relative) => match read_declared_file(package_root, relative) {
            Ok(file) => vec![file],
            Err(LookupError::NotFound) => {
                note = Some("declared license_file was missing; used root license files");
                scan_root(package_root, kind)?
            }
            Err(error) => return Err(kind.reason(map_lookup_error(error))),
        },
        None => scan_root(package_root, kind)?,
    };
    if files.is_empty() {
        return Err(kind.reason(Failure::Missing));
    }
    files.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(ResolvedFiles { files, note })
}

fn scan_root(package_root: &Path, kind: AssetKind) -> Result<Vec<(String, Vec<u8>)>, &'static str> {
    let entries = fs::read_dir(package_root).map_err(|_| kind.reason(Failure::Missing))?;
    let mut listed = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|_| kind.reason(Failure::Unreadable))?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let file_type = entry
            .file_type()
            .map_err(|_| kind.reason(Failure::Unreadable))?;
        let kind_of_entry = if file_type.is_symlink() {
            EntryKind::Symlink
        } else if file_type.is_file() {
            EntryKind::File
        } else {
            EntryKind::Other
        };
        listed.push((name, kind_of_entry));
    }
    let names = select_names(listed, kind)?;
    let mut files = Vec::with_capacity(names.len());
    for name in names {
        let path = secure_relative_path(package_root, &name)
            .map_err(|error| kind.reason(map_lookup_error(error)))?;
        let bytes =
            read_bundled_file(&path).map_err(|error| kind.reason(map_lookup_error(error)))?;
        files.push((name, bytes));
    }
    Ok(files)
}

fn read_declared_file(
    package_root: &Path,
    relative: &str,
) -> Result<(String, Vec<u8>), LookupError> {
    let path = secure_relative_path(package_root, relative)?;
    let bytes = read_bundled_file(&path)?;
    let display = relative.rsplit('/').next().unwrap_or(relative).to_owned();
    Ok((display, bytes))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EntryKind {
    File,
    Symlink,
    Other,
}

fn select_names(
    entries: Vec<(String, EntryKind)>,
    kind: AssetKind,
) -> Result<Vec<String>, &'static str> {
    let mut by_folded_name = BTreeMap::<String, Vec<String>>::new();
    for (name, entry_kind) in entries {
        if !kind.matches(&name) {
            continue;
        }
        match entry_kind {
            EntryKind::Symlink => return Err(kind.reason(Failure::Unsafe)),
            EntryKind::File => by_folded_name
                .entry(name.to_ascii_lowercase())
                .or_default()
                .push(name),
            EntryKind::Other => {}
        }
    }
    if by_folded_name.values().any(|names| names.len() > 1) {
        return Err(kind.reason(Failure::Ambiguous));
    }
    Ok(by_folded_name.into_values().flatten().collect())
}

fn secure_relative_path(root: &Path, relative: &str) -> Result<PathBuf, LookupError> {
    if relative.is_empty() {
        return Err(LookupError::Unsafe);
    }
    let path = Path::new(relative);
    if path.is_absolute() {
        return Err(LookupError::Unsafe);
    }
    let mut current = root.to_path_buf();
    for component in path.components() {
        let Component::Normal(part) = component else {
            return Err(LookupError::Unsafe);
        };
        current.push(part);
        let metadata = fs::symlink_metadata(&current).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                LookupError::NotFound
            } else {
                LookupError::Unreadable
            }
        })?;
        if metadata.file_type().is_symlink() {
            return Err(LookupError::Unsafe);
        }
    }
    let metadata = fs::symlink_metadata(&current).map_err(|_| LookupError::Unreadable)?;
    if !metadata.file_type().is_file() {
        return Err(LookupError::NotRegular);
    }
    let canonical = fs::canonicalize(&current).map_err(|_| LookupError::Unreadable)?;
    if !canonical.starts_with(root) {
        return Err(LookupError::Unsafe);
    }
    Ok(canonical)
}

fn map_lookup_error(error: LookupError) -> Failure {
    match error {
        LookupError::NotFound => Failure::Missing,
        LookupError::Unsafe => Failure::Unsafe,
        LookupError::NotRegular => Failure::NotRegular,
        LookupError::TooLarge => Failure::TooLarge,
        LookupError::Unreadable => Failure::Unreadable,
    }
}

fn read_bundled_file(path: &Path) -> Result<Vec<u8>, LookupError> {
    let metadata = fs::metadata(path).map_err(|_| LookupError::Unreadable)?;
    if metadata.len() > MAX_BUNDLED_FILE_BYTES {
        return Err(LookupError::TooLarge);
    }
    let bytes = fs::read(path).map_err(|_| LookupError::Unreadable)?;
    if bytes.len() as u64 > MAX_BUNDLED_FILE_BYTES {
        return Err(LookupError::TooLarge);
    }
    Ok(bytes)
}

type AssetStore = BTreeMap<String, StoredAsset>;

struct StoredAsset {
    path: String,
    original: String,
    bytes: Vec<u8>,
}

enum BundleFailure {
    Budget,
    Collision(String),
}

/// Content-addressed archive path. The 128-bit prefix keeps every archive
/// entry well inside the tar name field for both `scatto-*` root prefixes;
/// the full SHA-256 and original file name stay in the notices document.
fn short_asset_path(kind: AssetKind, digest: &str) -> String {
    format!("{}/{}", kind.directory(), &digest[..32])
}

fn register_short_path(
    short_paths: &mut BTreeMap<String, String>,
    path: &str,
    digest: &str,
) -> Result<(), String> {
    match short_paths.get(path) {
        Some(existing) if existing == digest => Ok(()),
        Some(existing) => Err(format!(
            "notice asset path collision at {path}: sha256 {existing} and {digest}"
        )),
        None => {
            short_paths.insert(path.to_owned(), digest.to_owned());
            Ok(())
        }
    }
}

fn bundle_files(
    files: Vec<(String, Vec<u8>)>,
    kind: AssetKind,
    store: &mut AssetStore,
    short_paths: &mut BTreeMap<String, String>,
    existing_files: usize,
    total_bytes: &mut u64,
) -> Result<Vec<BundledRef>, BundleFailure> {
    let hashed = files
        .into_iter()
        .map(|(name, bytes)| (crate::sha256(&bytes), name, bytes))
        .collect::<Vec<_>>();
    let new_files = hashed
        .iter()
        .filter(|(digest, _, _)| !store.contains_key(digest))
        .collect::<Vec<_>>();
    let new_bytes = new_files
        .iter()
        .map(|(_, _, bytes)| bytes.len() as u64)
        .sum::<u64>();
    if exceeds_budget(existing_files, new_files.len(), *total_bytes, new_bytes) {
        return Err(BundleFailure::Budget);
    }
    for (digest, name, bytes) in new_files {
        let path = short_asset_path(kind, digest);
        register_short_path(short_paths, &path, digest).map_err(BundleFailure::Collision)?;
        *total_bytes += bytes.len() as u64;
        store.insert(
            digest.clone(),
            StoredAsset {
                path,
                original: name.clone(),
                bytes: bytes.clone(),
            },
        );
    }
    let mut refs = hashed
        .iter()
        .map(|(digest, _, _)| {
            let asset = &store[digest];
            BundledRef {
                path: asset.path.clone(),
                original: asset.original.clone(),
                sha256: digest.clone(),
            }
        })
        .collect::<Vec<_>>();
    refs.sort_by(|left, right| left.path.cmp(&right.path));
    refs.dedup_by(|left, right| left.path == right.path);
    Ok(refs)
}

fn exceeds_budget(
    existing_files: usize,
    new_files: usize,
    existing_bytes: u64,
    new_bytes: u64,
) -> bool {
    existing_files + new_files > MAX_BUNDLED_FILES || existing_bytes + new_bytes > MAX_BUNDLED_BYTES
}

fn bundled_entries(store: AssetStore) -> Vec<BundledFile> {
    let mut files = store
        .into_values()
        .map(|asset| BundledFile {
            path: asset.path,
            bytes: asset.bytes,
        })
        .collect::<Vec<_>>();
    files.sort_by(|left, right| left.path.cmp(&right.path));
    files
}

fn declared_license(package: &CargoPackage) -> String {
    let declared = package
        .license
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    match declared {
        Some(value) if is_spdx_expression(value) => value.to_owned(),
        Some(value) => format!("{NOASSERTION} (raw: {})", sanitize_inline(value)),
        None => NOASSERTION.to_owned(),
    }
}

fn sanitize_inline(value: &str) -> String {
    value
        .replace('`', "'")
        .replace(['\n', '\r'], " ")
        .trim()
        .to_owned()
}

#[derive(Clone, Copy)]
struct NoticeReport<'a> {
    target: &'a str,
    product_version: &'a str,
    source_commit: &'a str,
    packages: &'a [PackageNotice],
    unresolved: &'a [UnresolvedNotice],
    resolved: usize,
    license_texts: usize,
    notice_files: usize,
    bundled_bytes: u64,
}

fn render_markdown(preamble: &str, report: &NoticeReport<'_>) -> String {
    let NoticeReport {
        target,
        product_version,
        source_commit,
        packages,
        unresolved,
        resolved,
        license_texts,
        notice_files,
        bundled_bytes,
    } = *report;
    let status = if packages.is_empty() {
        "COMPLETE: the locked inventory has no third-party packages.".to_owned()
    } else if unresolved.is_empty() {
        format!(
            "COMPLETE: all {resolved} third-party packages have at least one license text and \
             at least one NOTICE/COPYRIGHT file bundled."
        )
    } else {
        format!(
            "INCOMPLETE: {} of {} third-party packages are unresolved for license text and/or \
             NOTICE/COPYRIGHT files. Public publication remains blocked until every entry is \
             resolved.",
            unresolved.len(),
            packages.len()
        )
    };
    let mut document = String::new();
    document.push_str(preamble);
    document.push_str(
        "\n\n---\n\n# Generated third-party license and notice inventory\n\n\
         This section is generated by `scatto-release` from Cargo metadata, package files and \
         explicitly pinned vendored assets. \
         Declared license values are reproduced from Cargo metadata; `NOASSERTION` means the \
         declaration is missing or is not a valid SPDX expression. Bundled files are copied \
         without modification. A package without any bundled license text or without any \
         NOTICE/COPYRIGHT file is unresolved: absence is recorded explicitly and is not treated \
         as legal irrelevance. This inventory does not conclude licenses and does not by itself \
         verify legal notice completeness. Bundled files are content-addressed as `L/<hash>` \
         (license) and `N/<hash>` (notice/copyright); the original file name and full SHA-256 \
         are listed for every package below.\n\n",
    );
    document.push_str(&format!("- Status: {status}\n"));
    document.push_str(&format!(
        "- Release: scatto {product_version} for {target}, source commit {source_commit}\n"
    ));
    document.push_str(&format!(
        "- Third-party packages: {} ({} resolved, {} unresolved)\n",
        packages.len(),
        resolved,
        unresolved.len()
    ));
    document.push_str(&format!(
        "- Bundled files: {license_texts} license, {notice_files} notice/copyright \
         ({bundled_bytes} bytes)\n\n"
    ));

    if !unresolved.is_empty() {
        document.push_str("## Unresolved packages\n\n| Package | Reason |\n| --- | --- |\n");
        for entry in unresolved {
            document.push_str(&format!(
                "| {} | {} |\n",
                sanitize_inline(&entry.package),
                entry.reason
            ));
        }
        document.push('\n');
    }

    document.push_str("## Packages\n\n");
    for package in packages {
        document.push_str(&format!("### {}\n\n", sanitize_inline(&package.package)));
        document.push_str(&format!("- Declared license: {}\n", package.declared));
        document.push_str(&format!(
            "- Cargo source: `{}`\n",
            sanitize_inline(&package.source)
        ));
        if let Some(note) = &package.note {
            document.push_str(&format!("- Note: {note}\n"));
        }
        document.push_str("- License text:\n");
        if package.license_files.is_empty() {
            document.push_str(&format!(
                "  - not bundled ({})\n",
                failure_reason(package, "missing-license-text")
            ));
        } else {
            for text in &package.license_files {
                document.push_str(&format!(
                    "  - `{}` (original: {}, sha256: {})\n",
                    text.path,
                    sanitize_inline(&text.original),
                    text.sha256
                ));
            }
        }
        document.push_str("- NOTICE/COPYRIGHT files:\n");
        if package.notice_files.is_empty() {
            document.push_str(&format!(
                "  - not bundled ({})\n",
                failure_reason(package, "missing-notice-file")
            ));
        } else {
            for text in &package.notice_files {
                document.push_str(&format!(
                    "  - `{}` (original: {}, sha256: {})\n",
                    text.path,
                    sanitize_inline(&text.original),
                    text.sha256
                ));
            }
        }
        document.push('\n');
    }
    document
}

fn failure_reason(package: &PackageNotice, default: &'static str) -> &'static str {
    package
        .failures
        .iter()
        .find(|reason| {
            reason.starts_with("unsafe-")
                || reason.starts_with("notice-")
                || reason.starts_with("license-")
                || reason.starts_with("ambiguous-")
                || reason.starts_with("bundle-")
        })
        .copied()
        .unwrap_or(default)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(1);

    fn temporary_directory(label: &str) -> PathBuf {
        let id = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
        let directory = std::env::temp_dir().join(format!(
            "scatto-notices-{label}-{}-{id}",
            std::process::id()
        ));
        if directory.exists() {
            fs::remove_dir_all(&directory).expect("cleanup old directory");
        }
        fs::create_dir_all(&directory).expect("create directory");
        directory
    }

    fn metadata_for(root: &Path, packages: Vec<CargoPackage>) -> CargoMetadata {
        crate::sbom::test_support::metadata(packages, root.to_string_lossy().into_owned())
    }

    fn registry_package(
        root: &Path,
        name: &str,
        license: Option<&str>,
        license_file: Option<&str>,
    ) -> CargoPackage {
        let package_root = root.join(name);
        fs::create_dir_all(&package_root).expect("create package root");
        let manifest = package_root.join("Cargo.toml");
        fs::write(&manifest, "[package]\nname = \"x\"\nversion = \"0.1.0\"\n").expect("manifest");
        CargoPackage {
            id: format!("registry+https://github.com/rust-lang/crates.io-index#{name}@0.1.0"),
            name: name.to_owned(),
            version: "0.1.0".to_owned(),
            license: license.map(str::to_owned),
            license_file: license_file.map(str::to_owned),
            source: Some("registry+https://github.com/rust-lang/crates.io-index".to_owned()),
            manifest_path: manifest.to_string_lossy().into_owned(),
        }
    }

    fn workspace_preamble(root: &Path) {
        fs::write(
            root.join(NOTICES_FILE_NAME),
            "# Third-party notices\n\nIntro.\n",
        )
        .expect("preamble");
    }

    #[test]
    fn sqlite_release_gate_allows_absent_notice_but_requires_license_text() {
        let directory = temporary_directory("sqlite-fail-closed");
        let root_id = "path+file:///fixture/scatto-sqlite-adapter#0.1.0".to_owned();
        let dependency = registry_package(&directory, "rusqlite", Some("MIT"), None);
        let dependency_id = dependency.id.clone();
        let metadata = CargoMetadata {
            packages: vec![
                CargoPackage {
                    id: root_id.clone(),
                    name: "scatto-sqlite-adapter".to_owned(),
                    version: "0.1.0".to_owned(),
                    license: Some("MIT OR Apache-2.0".to_owned()),
                    license_file: None,
                    source: None,
                    manifest_path: "/fixture/scatto-sqlite-adapter/Cargo.toml".to_owned(),
                },
                dependency,
            ],
            resolve: crate::sbom::CargoResolve {
                nodes: vec![crate::sbom::CargoNode {
                    id: root_id,
                    deps: vec![crate::sbom::CargoNodeDep { pkg: dependency_id }],
                }],
            },
            workspace_root: directory.to_string_lossy().into_owned(),
        };
        let generated = GeneratedNotices {
            bytes: Vec::new(),
            packages: 1,
            resolved: 0,
            unresolved: vec![UnresolvedNotice {
                package: "rusqlite@0.1.0".to_owned(),
                reason: "missing-notice-file".to_owned(),
            }],
            license_texts: Vec::new(),
            notice_files: Vec::new(),
            bundled_bytes: 0,
        };
        require_complete_for_roots(&generated, &metadata, "scatto-sqlite-adapter")
            .expect("an absent optional notice file is not itself a legal obligation");
        let mut missing_license = generated;
        missing_license.unresolved[0].reason =
            "missing-license-text; missing-notice-file".to_owned();
        let error =
            require_complete_for_roots(&missing_license, &metadata, "scatto-sqlite-adapter")
                .expect_err("missing declared license text must block packaging");
        assert!(error.to_string().contains("missing-license-text"));
        fs::remove_dir_all(directory).expect("cleanup");
    }

    fn copy_vendored_psl(root: &Path) {
        let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../scatto-net/data");
        let destination = root.join("crates/scatto-net/data");
        fs::create_dir_all(&destination).expect("create vendored asset directory");
        for name in ["public_suffix_list.dat", "README.md", "MPL-2.0.txt"] {
            fs::copy(source_root.join(name), destination.join(name))
                .unwrap_or_else(|error| panic!("copy vendored asset {name}: {error}"));
        }
    }

    #[test]
    fn vendored_psl_bundles_official_license_but_stays_unresolved_without_notice() {
        let directory = temporary_directory("vendored-psl");
        workspace_preamble(&directory);
        copy_vendored_psl(&directory);
        let generated = generate(
            &metadata_for(&directory, Vec::new()),
            &directory,
            "aarch64-apple-darwin",
            "0.1.0",
            &"d".repeat(40),
        )
        .expect("notices with vendored PSL");

        assert_eq!(generated.packages, 1);
        assert_eq!(generated.resolved, 0);
        assert_eq!(generated.unresolved.len(), 1);
        assert_eq!(generated.unresolved[0].reason, "missing-notice-file");
        assert_eq!(generated.license_texts.len(), 1);
        assert!(generated.notice_files.is_empty());
        let license = &generated.license_texts[0];
        assert!(license.path.starts_with("L/"));
        assert!(
            license
                .bytes
                .starts_with(b"Mozilla Public License Version 2.0\n")
        );
        let report = String::from_utf8(generated.bytes).expect("notice report");
        assert!(report.contains("public-suffix-list@38e0f384d199f2c98b7417f699adfbe1df144e49"));
        assert!(report.contains("MPL-2.0"));
        assert!(report.contains("missing-notice-file"));
        assert!(report.contains("INCOMPLETE"));
        fs::remove_dir_all(directory).expect("cleanup");
    }

    fn run(root: &Path, package: CargoPackage) -> GeneratedNotices {
        generate(
            &metadata_for(root, vec![package]),
            root,
            "aarch64-apple-darwin",
            "0.1.0",
            &"d".repeat(40),
        )
        .expect("notices")
    }

    #[test]
    fn complete_package_bundles_license_and_notice() {
        let directory = temporary_directory("complete");
        workspace_preamble(&directory);
        let package = registry_package(&directory, "alpha", Some("MIT"), Some("texts/MIT.txt"));
        fs::create_dir_all(directory.join("alpha/texts")).expect("license dir");
        fs::write(directory.join("alpha/texts/MIT.txt"), "MIT text\n").expect("license");
        fs::write(directory.join("alpha/NOTICE"), "Notice text\n").expect("notice");
        let generated = run(&directory, package);
        assert_eq!(generated.packages, 1);
        assert_eq!(generated.resolved, 1);
        assert!(generated.unresolved.is_empty());
        assert_eq!(generated.license_texts.len(), 1);
        assert_eq!(generated.notice_files.len(), 1);
        assert!(
            generated
                .notice_files
                .iter()
                .all(|file| file.path.starts_with(NOTICE_DIR))
        );
        let text = String::from_utf8(generated.bytes.clone()).expect("markdown");
        assert!(text.contains("Status: COMPLETE"));
        assert!(text.contains("NOTICE/COPYRIGHT files:"));
        assert!(text.contains("`N/"));
        assert!(text.contains("original: NOTICE"));
        let repeated = run(
            &directory,
            registry_package(&directory, "alpha", Some("MIT"), Some("texts/MIT.txt")),
        );
        assert_eq!(generated.bytes, repeated.bytes);
        fs::remove_dir_all(directory).expect("cleanup");
    }

    #[test]
    fn missing_license_and_notice_are_reported() {
        let directory = temporary_directory("missing");
        workspace_preamble(&directory);
        let generated = run(
            &directory,
            registry_package(&directory, "beta", Some("Apache-2.0"), None),
        );
        assert_eq!(generated.resolved, 0);
        assert_eq!(generated.unresolved.len(), 1);
        assert_eq!(
            generated.unresolved[0].reason,
            "missing-license-text; missing-notice-file"
        );
        let text = String::from_utf8(generated.bytes).expect("markdown");
        assert!(text.contains("Status: INCOMPLETE"));
        assert!(text.contains("missing-license-text"));
        assert!(text.contains("missing-notice-file"));
        assert!(text.contains("Public publication remains blocked"));
        fs::remove_dir_all(directory).expect("cleanup");
    }

    #[test]
    fn license_without_notice_file_is_unresolved() {
        let directory = temporary_directory("notice-absence");
        workspace_preamble(&directory);
        let package = registry_package(&directory, "gamma", Some("MIT"), None);
        fs::write(directory.join("gamma/LICENSE"), "MIT text\n").expect("license");
        let generated = run(&directory, package);
        assert_eq!(generated.resolved, 0);
        assert_eq!(generated.unresolved[0].reason, "missing-notice-file");
        let text = String::from_utf8(generated.bytes).expect("markdown");
        assert!(text.contains("not bundled (missing-notice-file)"));
        fs::remove_dir_all(directory).expect("cleanup");
    }

    #[test]
    fn missing_declared_license_file_falls_back_to_root_licenses() {
        let directory = temporary_directory("fallback");
        workspace_preamble(&directory);
        let package = registry_package(
            &directory,
            "delta",
            Some("MIT"),
            Some("LICENSE-DECLARED-MISSING"),
        );
        fs::write(directory.join("delta/LICENSE"), "root text\n").expect("license");
        fs::write(directory.join("delta/COPYRIGHT"), "copyright text\n").expect("copyright");
        let generated = run(&directory, package);
        assert_eq!(generated.resolved, 1);
        let text = String::from_utf8(generated.bytes).expect("markdown");
        assert!(text.contains("declared license_file was missing"));
        fs::remove_dir_all(directory).expect("cleanup");
    }

    #[test]
    fn ambiguous_case_variant_names_are_rejected_per_kind() {
        let selected = select_names(
            vec![
                ("LICENSE".to_owned(), EntryKind::File),
                ("license".to_owned(), EntryKind::File),
            ],
            AssetKind::License,
        );
        assert_eq!(selected, Err("ambiguous-license-filenames"));
        let selected = select_names(
            vec![
                ("NOTICE".to_owned(), EntryKind::File),
                ("notice".to_owned(), EntryKind::File),
            ],
            AssetKind::Notice,
        );
        assert_eq!(selected, Err("ambiguous-notice-filenames"));
        let selected = select_names(
            vec![
                ("LICENSE-MIT".to_owned(), EntryKind::File),
                ("LICENSE-APACHE".to_owned(), EntryKind::File),
                ("NOTICE".to_owned(), EntryKind::File),
            ],
            AssetKind::License,
        );
        assert_eq!(
            selected,
            Ok(vec!["LICENSE-APACHE".to_owned(), "LICENSE-MIT".to_owned()])
        );
    }

    #[test]
    fn traversal_and_symlink_paths_are_rejected_for_both_kinds() {
        let directory = temporary_directory("traversal");
        workspace_preamble(&directory);
        let escaped = registry_package(
            &directory,
            "epsilon",
            Some("MIT"),
            Some("../escape/LICENSE"),
        );
        fs::write(directory.join("escape.txt"), "outside\n").expect("outside");
        let generated = run(&directory, escaped);
        assert!(
            generated.unresolved[0]
                .reason
                .contains("unsafe-license-path")
        );

        let linked = registry_package(&directory, "zeta", Some("MIT"), None);
        fs::write(directory.join("zeta/LICENSE"), "inside\n").expect("license");
        fs::write(directory.join("zeta/COPYRIGHT"), "copyright\n").expect("copyright");
        symlink(
            directory.join("zeta/COPYRIGHT"),
            directory.join("zeta/NOTICE-link"),
        )
        .expect("symlink");
        let generated = run(&directory, linked);
        assert!(
            generated.unresolved[0]
                .reason
                .contains("unsafe-notice-path")
        );
        fs::remove_dir_all(directory).expect("cleanup");
    }

    #[test]
    fn oversized_license_and_notice_files_are_rejected() {
        let directory = temporary_directory("size");
        workspace_preamble(&directory);
        let package = registry_package(&directory, "eta", Some("MIT"), None);
        fs::write(
            directory.join("eta/LICENSE"),
            vec![b'a'; MAX_BUNDLED_FILE_BYTES as usize + 1],
        )
        .expect("license");
        fs::write(directory.join("eta/NOTICE"), "notice\n").expect("notice");
        let generated = run(&directory, package);
        assert!(
            generated.unresolved[0]
                .reason
                .contains("license-text-too-large")
        );

        let package = registry_package(&directory, "theta", Some("MIT"), None);
        fs::write(directory.join("theta/LICENSE"), "MIT\n").expect("license");
        fs::write(
            directory.join("theta/NOTICE"),
            vec![b'b'; MAX_BUNDLED_FILE_BYTES as usize + 1],
        )
        .expect("notice");
        let generated = run(&directory, package);
        assert!(
            generated.unresolved[0]
                .reason
                .contains("notice-file-too-large")
        );
        fs::remove_dir_all(directory).expect("cleanup");
    }

    #[test]
    fn aggregate_bundle_budget_is_bounded() {
        assert!(!exceeds_budget(MAX_BUNDLED_FILES - 1, 1, 0, 0));
        assert!(exceeds_budget(MAX_BUNDLED_FILES, 1, 0, 0));
        assert!(!exceeds_budget(0, 1, MAX_BUNDLED_BYTES - 1, 1));
        assert!(exceeds_budget(0, 1, MAX_BUNDLED_BYTES, 1));
    }

    #[test]
    fn short_asset_paths_are_fixed_and_collisions_fail_closed() {
        let digest = "f".repeat(64);
        let path = short_asset_path(AssetKind::License, &digest);
        assert_eq!(path, format!("L/{}", &digest[..32]));
        assert_eq!(path.len(), 34);
        let mut short_paths = BTreeMap::new();
        assert!(register_short_path(&mut short_paths, &path, &digest).is_ok());
        assert!(register_short_path(&mut short_paths, &path, &digest).is_ok());
        assert!(register_short_path(&mut short_paths, &path, &"e".repeat(64)).is_err());
    }

    #[test]
    #[ignore = "reads the real workspace lockfile and cargo metadata"]
    fn real_workspace_notice_inventory() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let metadata = crate::sbom::read_metadata(&root, crate::host_target()).expect("metadata");
        let generated = generate(
            &metadata,
            &root,
            crate::host_target(),
            "0.1.0",
            &"e".repeat(40),
        )
        .expect("notices");
        println!(
            "notice inventory: {} packages, {} resolved, {} unresolved, {} license, {} notice, {} bytes",
            generated.packages,
            generated.resolved,
            generated.unresolved.len(),
            generated.license_texts.len(),
            generated.notice_files.len(),
            generated.bundled_bytes
        );
        println!(
            "notice inventory sha256: {}",
            crate::sha256(&generated.bytes)
        );
        for entry in &generated.unresolved {
            println!("unresolved {}: {}", entry.package, entry.reason);
        }
        assert!(generated.packages > 200);
    }
}
