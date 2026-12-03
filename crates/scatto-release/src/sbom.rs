use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::path::Path;
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::ReleaseError;

pub(crate) const SBOM_FILE_NAME: &str = "SBOM.spdx.json";
pub(crate) const SBOM_FORMAT: &str = "SPDX-2.3";

const DOCUMENT_SPDXID: &str = "SPDXRef-DOCUMENT";
const BUNDLE_SPDXID: &str = "SPDXRef-Package-scatto-bundle";
const NOASSERTION: &str = "NOASSERTION";
const DATA_LICENSE: &str = "CC0-1.0";
const SCATTO_LICENSE: &str = "MIT OR Apache-2.0";
const MAX_METADATA_BYTES: u64 = 64 * 1024 * 1024;
const MAX_VENDORED_BYTES: u64 = 1_048_576;
const PUBLIC_SUFFIX_LIST_PATH: &str = "crates/scatto-net/data/public_suffix_list.dat";
const PUBLIC_SUFFIX_LIST_README: &str = "crates/scatto-net/data/README.md";
const PUBLIC_SUFFIX_LIST_LICENSE: &str = "crates/scatto-net/data/MPL-2.0.txt";
const PUBLIC_SUFFIX_LIST_NAME: &str = "public-suffix-list";

/// The release roots whose dependency closure describes the packaged toolchain.
const TOOLCHAIN_ROOTS: [&str; 2] = ["scatto-cli", "scatto-runtime"];

#[derive(Debug)]
pub(crate) struct GeneratedSbom {
    pub bytes: Vec<u8>,
    pub packages: usize,
    pub license_noassertion: Vec<String>,
}

#[derive(Debug)]
pub(crate) struct VendoredPsl {
    pub(crate) path: &'static str,
    pub(crate) source: String,
    pub(crate) commit: String,
    pub(crate) sha256: String,
    pub(crate) license_sha256: String,
    pub(crate) license_text: Vec<u8>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CargoMetadata {
    pub(crate) packages: Vec<CargoPackage>,
    pub(crate) resolve: CargoResolve,
    pub(crate) workspace_root: String,
}

#[derive(Debug, Deserialize, Clone)]
pub(crate) struct CargoPackage {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) version: String,
    pub(crate) license: Option<String>,
    pub(crate) license_file: Option<String>,
    pub(crate) source: Option<String>,
    pub(crate) manifest_path: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CargoResolve {
    pub(crate) nodes: Vec<CargoNode>,
}

#[derive(Debug, Deserialize, Clone)]
pub(crate) struct CargoNode {
    pub(crate) id: String,
    pub(crate) deps: Vec<CargoNodeDep>,
}

#[derive(Debug, Deserialize, Clone)]
pub(crate) struct CargoNodeDep {
    pub(crate) pkg: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CargoLock {
    #[serde(default)]
    package: Vec<CargoLockPackage>,
}

#[derive(Debug, Deserialize)]
struct CargoLockPackage {
    name: String,
    version: String,
    #[serde(default)]
    source: Option<String>,
    checksum: Option<String>,
}

#[derive(Debug, Serialize)]
struct SpdxDocument {
    #[serde(rename = "spdxVersion")]
    spdx_version: &'static str,
    #[serde(rename = "dataLicense")]
    data_license: &'static str,
    #[serde(rename = "SPDXID")]
    spdxid: &'static str,
    name: String,
    #[serde(rename = "documentNamespace")]
    document_namespace: String,
    #[serde(rename = "creationInfo")]
    creation_info: SpdxCreationInfo,
    #[serde(rename = "documentDescribes")]
    document_describes: Vec<&'static str>,
    packages: Vec<SpdxPackage>,
    relationships: Vec<SpdxRelationship>,
    comment: String,
}

#[derive(Debug, Serialize)]
struct SpdxCreationInfo {
    created: String,
    creators: Vec<String>,
    #[serde(rename = "licenseListVersion")]
    license_list_version: &'static str,
    comment: String,
}

#[derive(Debug, Serialize)]
struct SpdxPackage {
    #[serde(rename = "SPDXID")]
    spdxid: String,
    name: String,
    #[serde(rename = "versionInfo", skip_serializing_if = "Option::is_none")]
    version_info: Option<String>,
    supplier: &'static str,
    #[serde(rename = "downloadLocation")]
    download_location: String,
    #[serde(rename = "filesAnalyzed")]
    files_analyzed: bool,
    #[serde(rename = "licenseConcluded")]
    license_concluded: &'static str,
    #[serde(rename = "licenseDeclared")]
    license_declared: String,
    #[serde(rename = "copyrightText")]
    copyright_text: &'static str,
    #[serde(rename = "primaryPackagePurpose")]
    primary_package_purpose: &'static str,
    #[serde(rename = "sourceInfo", skip_serializing_if = "Option::is_none")]
    source_info: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    checksums: Vec<SpdxChecksum>,
    #[serde(rename = "externalRefs", skip_serializing_if = "Vec::is_empty")]
    external_refs: Vec<SpdxExternalRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    comment: Option<String>,
}

#[derive(Debug, Serialize)]
struct SpdxChecksum {
    algorithm: &'static str,
    #[serde(rename = "checksumValue")]
    checksum_value: String,
}

#[derive(Debug, Serialize)]
struct SpdxExternalRef {
    #[serde(rename = "referenceCategory")]
    reference_category: &'static str,
    #[serde(rename = "referenceType")]
    reference_type: &'static str,
    #[serde(rename = "referenceLocator")]
    reference_locator: String,
}

#[derive(Debug, Serialize)]
struct SpdxRelationship {
    #[serde(rename = "spdxElementId")]
    spdx_element_id: String,
    #[serde(rename = "relationshipType")]
    relationship_type: String,
    #[serde(rename = "relatedSpdxElement")]
    related_spdx_element: String,
}

pub(crate) fn resolve_created(
    explicit: Option<&str>,
    source_root: &Path,
    source_commit: &str,
) -> Result<String, ReleaseError> {
    if let Some(value) = explicit {
        validate_created(value)?;
        return Ok(value.to_owned());
    }
    if let Some(value) = env::var_os("SOURCE_DATE_EPOCH") {
        let value = value
            .to_str()
            .ok_or_else(|| ReleaseError::new("SOURCE_DATE_EPOCH is not valid UTF-8"))?;
        let seconds = value.parse::<u64>().map_err(|_| {
            ReleaseError::new(format!(
                "SOURCE_DATE_EPOCH must be a Unix timestamp in seconds, found `{value}`"
            ))
        })?;
        return Ok(utc_from_unix_seconds(seconds));
    }
    let seconds = git_commit_seconds(source_root, source_commit)?;
    Ok(utc_from_unix_seconds(seconds))
}

pub(crate) fn read_metadata(
    source_root: &Path,
    target: &str,
) -> Result<CargoMetadata, ReleaseError> {
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = Command::new(cargo)
        .args([
            "metadata",
            "--format-version",
            "1",
            "--locked",
            "--filter-platform",
            target,
        ])
        .current_dir(source_root)
        .output()
        .map_err(|error| ReleaseError::io("execute cargo metadata", source_root, error))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let excerpt = stderr.trim().chars().take(2_000).collect::<String>();
        return Err(ReleaseError::new(format!(
            "cargo metadata failed with {}: {excerpt}",
            output.status
        )));
    }
    if output.stdout.len() as u64 > MAX_METADATA_BYTES {
        return Err(ReleaseError::new(format!(
            "cargo metadata output exceeds {MAX_METADATA_BYTES} bytes"
        )));
    }
    serde_json::from_slice(&output.stdout).map_err(|error| {
        ReleaseError::new(format!("cargo metadata returned invalid JSON: {error}"))
    })
}

pub(crate) fn read_sqlite_metadata(
    source_root: &Path,
    target: &str,
) -> Result<(CargoMetadata, CargoLock), ReleaseError> {
    let manifest = source_root.join("crates/scatto-sqlite-adapter/Cargo.toml");
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = Command::new(cargo)
        .args([
            "metadata",
            "--format-version",
            "1",
            "--locked",
            "--filter-platform",
            target,
            "--manifest-path",
        ])
        .arg(&manifest)
        .current_dir(source_root)
        .output()
        .map_err(|error| {
            ReleaseError::io("execute SQLite adapter cargo metadata", &manifest, error)
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let excerpt = stderr.trim().chars().take(2_000).collect::<String>();
        return Err(ReleaseError::new(format!(
            "SQLite adapter cargo metadata failed with {}: {excerpt}",
            output.status
        )));
    }
    if output.stdout.len() as u64 > MAX_METADATA_BYTES {
        return Err(ReleaseError::new(format!(
            "SQLite adapter cargo metadata output exceeds {MAX_METADATA_BYTES} bytes"
        )));
    }
    let metadata = serde_json::from_slice(&output.stdout).map_err(|error| {
        ReleaseError::new(format!(
            "SQLite adapter cargo metadata returned invalid JSON: {error}"
        ))
    })?;
    let lock_path = manifest.with_file_name("Cargo.lock");
    let contents = fs::read_to_string(&lock_path).map_err(|error| {
        ReleaseError::io("read SQLite adapter Cargo lockfile", &lock_path, error)
    })?;
    let lock = toml::from_str(&contents).map_err(|error| {
        ReleaseError::new(format!(
            "parse SQLite adapter Cargo.lock {}: {error}",
            lock_path.display()
        ))
    })?;
    Ok((metadata, lock))
}

pub(crate) fn merge_metadata(
    destination: &mut CargoMetadata,
    addition: CargoMetadata,
) -> Result<(), ReleaseError> {
    for package in addition.packages {
        if let Some(previous) = destination
            .packages
            .iter()
            .find(|item| item.id == package.id)
        {
            if previous.name != package.name || previous.version != package.version {
                return Err(ReleaseError::new(format!(
                    "Cargo metadata package ID {} has conflicting identity",
                    package.id
                )));
            }
        } else {
            destination.packages.push(package);
        }
    }
    for mut node in addition.resolve.nodes {
        if let Some(previous) = destination
            .resolve
            .nodes
            .iter_mut()
            .find(|item| item.id == node.id)
        {
            for dependency in node.deps.drain(..) {
                if !previous.deps.iter().any(|item| item.pkg == dependency.pkg) {
                    previous.deps.push(dependency);
                }
            }
            previous
                .deps
                .sort_by(|left, right| left.pkg.cmp(&right.pkg));
        } else {
            node.deps.sort_by(|left, right| left.pkg.cmp(&right.pkg));
            destination.resolve.nodes.push(node);
        }
    }
    destination
        .packages
        .sort_by(|left, right| left.id.cmp(&right.id));
    destination
        .resolve
        .nodes
        .sort_by(|left, right| left.id.cmp(&right.id));
    Ok(())
}

pub(crate) fn merge_lockfile(
    destination: &mut CargoLock,
    addition: CargoLock,
) -> Result<(), ReleaseError> {
    for package in addition.package {
        if let Some(previous) = destination.package.iter().find(|item| {
            item.name == package.name
                && item.version == package.version
                && item.source == package.source
        }) {
            if previous.checksum != package.checksum {
                return Err(ReleaseError::new(format!(
                    "Cargo lockfiles disagree on checksum for {} {} from {}",
                    package.name,
                    package.version,
                    package.source.as_deref().unwrap_or("a local source")
                )));
            }
        } else {
            destination.package.push(package);
        }
    }
    destination.package.sort_by(|left, right| {
        (&left.name, &left.version, &left.source).cmp(&(&right.name, &right.version, &right.source))
    });
    Ok(())
}

pub(crate) fn read_lockfile(source_root: &Path) -> Result<CargoLock, ReleaseError> {
    let path = source_root.join("Cargo.lock");
    let contents = fs::read_to_string(&path)
        .map_err(|error| ReleaseError::io("read Cargo lockfile", &path, error))?;
    toml::from_str(&contents)
        .map_err(|error| ReleaseError::new(format!("parse Cargo.lock {}: {error}", path.display())))
}

pub(crate) fn read_public_suffix_list(
    source_root: &Path,
) -> Result<Option<VendoredPsl>, ReleaseError> {
    let asset_path = source_root.join(PUBLIC_SUFFIX_LIST_PATH);
    if !asset_path.exists() {
        return Ok(None);
    }
    let asset = read_vendored_file(&asset_path, PUBLIC_SUFFIX_LIST_PATH)?;
    let readme_path = source_root.join(PUBLIC_SUFFIX_LIST_README);
    let readme = read_vendored_file(&readme_path, PUBLIC_SUFFIX_LIST_README)?;
    let readme = std::str::from_utf8(&readme)
        .map_err(|_| ReleaseError::new("vendored PSL README is not valid UTF-8"))?;

    if !asset.starts_with(
        b"// This Source Code Form is subject to the terms of the Mozilla Public\n// License, v. 2.0.",
    ) {
        return Err(ReleaseError::new(
            "vendored PSL does not carry the expected Mozilla Public License 2.0 header",
        ));
    }
    let source = provenance_value(readme, "Source:").ok_or_else(|| {
        ReleaseError::new("vendored PSL README does not record the upstream source")
    })?;
    let commit = provenance_value(readme, "Commit:").ok_or_else(|| {
        ReleaseError::new("vendored PSL README does not record the source commit")
    })?;
    let declared_sha256 = provenance_value(readme, "SHA-256:")
        .ok_or_else(|| ReleaseError::new("vendored PSL README does not record the file SHA-256"))?;
    let declared_license = provenance_value(readme, "License:")
        .ok_or_else(|| ReleaseError::new("vendored PSL README does not record the license"))?;
    let declared_license_sha256 =
        provenance_value(readme, "License text SHA-256:").ok_or_else(|| {
            ReleaseError::new("vendored PSL README does not record the MPL text SHA-256")
        })?;
    if !declared_license.starts_with("Mozilla Public License 2.0") {
        return Err(ReleaseError::new(format!(
            "vendored PSL README license is not Mozilla Public License 2.0: `{declared_license}`"
        )));
    }
    if !commit.bytes().all(|byte| byte.is_ascii_hexdigit()) || commit.len() != 40 {
        return Err(ReleaseError::new(format!(
            "vendored PSL commit must be a 40-hex revision, found `{commit}`"
        )));
    }
    let actual_sha256 = crate::sha256(&asset);
    if actual_sha256 != declared_sha256 {
        return Err(ReleaseError::new(format!(
            "vendored PSL SHA-256 mismatch: README records {declared_sha256}, file hashes to {actual_sha256}"
        )));
    }
    let license_text = read_vendored_file(
        &source_root.join(PUBLIC_SUFFIX_LIST_LICENSE),
        PUBLIC_SUFFIX_LIST_LICENSE,
    )?;
    if !license_text.starts_with(b"Mozilla Public License Version 2.0\n") {
        return Err(ReleaseError::new(
            "vendored MPL text is not the Mozilla Public License Version 2.0 text",
        ));
    }
    let license_sha256 = crate::sha256(&license_text);
    if license_sha256 != declared_license_sha256 {
        return Err(ReleaseError::new(format!(
            "vendored MPL text SHA-256 mismatch: README records {declared_license_sha256}, file hashes to {license_sha256}"
        )));
    }

    Ok(Some(VendoredPsl {
        path: PUBLIC_SUFFIX_LIST_PATH,
        source: source.to_owned(),
        commit: commit.to_owned(),
        sha256: actual_sha256,
        license_sha256,
        license_text,
    }))
}

fn read_vendored_file(path: &Path, relative: &str) -> Result<Vec<u8>, ReleaseError> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| ReleaseError::io("inspect vendored release asset", path, error))?;
    if !metadata.file_type().is_file() {
        return Err(ReleaseError::new(format!(
            "vendored release asset must be a regular file: {relative}"
        )));
    }
    if metadata.len() > MAX_VENDORED_BYTES {
        return Err(ReleaseError::new(format!(
            "vendored release asset exceeds {MAX_VENDORED_BYTES} bytes: {relative}"
        )));
    }
    let bytes = fs::read(path)
        .map_err(|error| ReleaseError::io("read vendored release asset", path, error))?;
    if bytes.len() as u64 > MAX_VENDORED_BYTES {
        return Err(ReleaseError::new(format!(
            "vendored release asset exceeds {MAX_VENDORED_BYTES} bytes: {relative}"
        )));
    }
    Ok(bytes)
}

fn provenance_value<'a>(readme: &'a str, key: &str) -> Option<&'a str> {
    readme.lines().find_map(|line| {
        let line = line.trim().strip_prefix("- ").unwrap_or(line.trim());
        let value = line.strip_prefix(key)?.trim();
        let value = value.trim_matches('`').trim();
        (!value.is_empty()).then_some(value)
    })
}

pub(crate) fn build(
    metadata: &CargoMetadata,
    lock: &CargoLock,
    target: &str,
    product_version: &str,
    source_commit: &str,
    created: &str,
    adapter_packages: &[&str],
) -> Result<GeneratedSbom, ReleaseError> {
    let checksums = lock_checksums(lock)?;
    let vendored_psl = if adapter_packages.contains(&"scatto-net-adapter") {
        let asset =
            read_public_suffix_list(Path::new(&metadata.workspace_root))?.ok_or_else(|| {
                ReleaseError::new(
                    "network adapter release requires the vendored Public Suffix List at \
                 crates/scatto-net/data/public_suffix_list.dat",
                )
            })?;
        Some(asset)
    } else {
        None
    };
    let mut ordered = metadata.packages.iter().collect::<Vec<_>>();
    ordered.sort_by(|left, right| {
        (
            left.name.as_str(),
            left.version.as_str(),
            left.source.as_deref().unwrap_or(""),
            left.id.as_str(),
        )
            .cmp(&(
                right.name.as_str(),
                right.version.as_str(),
                right.source.as_deref().unwrap_or(""),
                right.id.as_str(),
            ))
    });

    let mut used_ids = BTreeSet::new();
    let mut ids_by_package = BTreeMap::new();
    let mut packages = Vec::with_capacity(ordered.len() + 2);
    let mut license_noassertion = Vec::new();
    packages.push(bundle_package(target, product_version, source_commit));

    for package in ordered {
        let id = spdx_id_for(package, &mut used_ids)?;
        ids_by_package.insert(package.id.clone(), id.clone());
        let (license_declared, comment) = declared_license(package, &mut license_noassertion);
        let (download_location, source_info) = download_location(package, metadata);
        let mut package_checksums = Vec::new();
        if let Some(value) = checksums.get(&(
            package.name.clone(),
            package.version.clone(),
            package.source.clone(),
        )) {
            package_checksums.push(SpdxChecksum {
                algorithm: "SHA256",
                checksum_value: value.clone(),
            });
        }
        let mut external_refs = Vec::new();
        if package
            .source
            .as_deref()
            .is_some_and(|source| source.starts_with("registry+"))
        {
            external_refs.push(SpdxExternalRef {
                reference_category: "PACKAGE-MANAGER",
                reference_type: "purl",
                reference_locator: format!(
                    "pkg:cargo/{}@{}",
                    purl_escape(&package.name),
                    purl_escape(&package.version)
                ),
            });
        }
        packages.push(SpdxPackage {
            spdxid: id,
            name: package.name.clone(),
            version_info: Some(package.version.clone()),
            supplier: NOASSERTION,
            download_location,
            files_analyzed: false,
            license_concluded: NOASSERTION,
            license_declared,
            copyright_text: NOASSERTION,
            primary_package_purpose: "LIBRARY",
            source_info,
            checksums: package_checksums,
            external_refs,
            comment,
        });
    }

    let vendored_psl_id = if let Some(asset) = &vendored_psl {
        let spdxid = format!("SPDXRef-Package-{PUBLIC_SUFFIX_LIST_NAME}");
        if !used_ids.insert(spdxid.clone()) {
            return Err(ReleaseError::new(
                "vendored Public Suffix List SPDX identity collides with a Cargo package",
            ));
        }
        packages.push(vendored_package(asset, spdxid.clone()));
        Some(spdxid)
    } else {
        None
    };

    license_noassertion.sort();
    license_noassertion.dedup();

    let mut root_ids = Vec::new();
    for name in TOOLCHAIN_ROOTS.iter().chain(adapter_packages.iter()) {
        root_ids.push(root_package_id(metadata, &ids_by_package, name)?);
    }

    let mut edges = BTreeSet::new();
    edges.insert((
        DOCUMENT_SPDXID.to_owned(),
        "DESCRIBES".to_owned(),
        BUNDLE_SPDXID.to_owned(),
    ));
    for root in &root_ids {
        edges.insert((
            BUNDLE_SPDXID.to_owned(),
            "DEPENDS_ON".to_owned(),
            root.clone(),
        ));
    }
    if let Some(vendored_psl_id) = vendored_psl_id {
        edges.insert((
            BUNDLE_SPDXID.to_owned(),
            "DEPENDS_ON".to_owned(),
            vendored_psl_id,
        ));
    }
    for node in &metadata.resolve.nodes {
        let from = ids_by_package.get(&node.id).ok_or_else(|| {
            ReleaseError::new(format!(
                "Cargo metadata node {} has no package record",
                node.id
            ))
        })?;
        for dep in &node.deps {
            let to = ids_by_package.get(&dep.pkg).ok_or_else(|| {
                ReleaseError::new(format!(
                    "Cargo metadata dependency {} has no package record",
                    dep.pkg
                ))
            })?;
            edges.insert((from.clone(), "DEPENDS_ON".to_owned(), to.clone()));
        }
    }
    let relationships = edges
        .into_iter()
        .map(|(from, kind, to)| SpdxRelationship {
            spdx_element_id: from,
            relationship_type: kind,
            related_spdx_element: to,
        })
        .collect::<Vec<_>>();

    let document = SpdxDocument {
        spdx_version: SBOM_FORMAT,
        data_license: DATA_LICENSE,
        spdxid: DOCUMENT_SPDXID,
        name: format!("scatto-{product_version}-{target}"),
        document_namespace: document_namespace(
            target,
            product_version,
            source_commit,
            created,
            lock,
            adapter_packages,
        ),
        creation_info: SpdxCreationInfo {
            created: created.to_owned(),
            creators: vec![format!(
                "Tool: scatto-release {}",
                env!("CARGO_PKG_VERSION")
            )],
            license_list_version: spdx::identifiers::VERSION,
            comment: "creationInfo.created is pinned from --sbom-created, SOURCE_DATE_EPOCH, \
                      or the source commit time so release archives stay byte-reproducible."
                .to_owned(),
        },
        document_describes: vec![BUNDLE_SPDXID],
        packages,
        relationships,
        comment: format!(
            "Generated by scatto-release {} from Cargo.lock and `cargo metadata \
             --locked --filter-platform {target}` for source commit {source_commit}; SPDX \
             identifiers were validated against list version {}. \
             It covers the full locked dependency inventory of the workspace plus \
             explicitly declared non-Cargo assets and does not list all archive file \
             contents. licenseDeclared reproduces supported Cargo SPDX declarations or \
             the validated provenance of a vendored asset; missing, unsupported or \
             unresolved custom-reference declarations are NOASSERTION. \
             licenseConcluded and copyrightText are NOASSERTION, so this document does \
             not conclude license terms or verify third-party notice completeness. \
             Public publication stays blocked until a separate notice/license \
             completeness gate approves this inventory.",
            env!("CARGO_PKG_VERSION"),
            spdx::identifiers::VERSION
        ),
    };
    let mut bytes = serde_json::to_vec_pretty(&document)
        .map_err(|error| ReleaseError::new(format!("serialize SPDX document: {error}")))?;
    bytes.push(b'\n');
    Ok(GeneratedSbom {
        bytes,
        packages: document.packages.len(),
        license_noassertion,
    })
}

fn document_namespace(
    target: &str,
    product_version: &str,
    source_commit: &str,
    created: &str,
    lock: &CargoLock,
    adapter_packages: &[&str],
) -> String {
    fn append_field(output: &mut Vec<u8>, value: &str) {
        output.extend_from_slice(&(value.len() as u64).to_le_bytes());
        output.extend_from_slice(value.as_bytes());
    }

    let mut identity = Vec::new();
    for field in [target, product_version, source_commit, created] {
        append_field(&mut identity, field);
    }
    let mut selected_adapters = adapter_packages.to_vec();
    selected_adapters.sort_unstable();
    selected_adapters.dedup();
    identity.extend_from_slice(&(selected_adapters.len() as u64).to_le_bytes());
    for adapter in selected_adapters {
        append_field(&mut identity, adapter);
    }

    let mut packages = lock.package.iter().collect::<Vec<_>>();
    packages.sort_by(|left, right| {
        (&left.name, &left.version, &left.source, &left.checksum).cmp(&(
            &right.name,
            &right.version,
            &right.source,
            &right.checksum,
        ))
    });
    identity.extend_from_slice(&(packages.len() as u64).to_le_bytes());
    for package in packages {
        append_field(&mut identity, &package.name);
        append_field(&mut identity, &package.version);
        append_field(&mut identity, package.source.as_deref().unwrap_or(""));
        append_field(&mut identity, package.checksum.as_deref().unwrap_or(""));
    }
    format!(
        "urn:scatto:spdx:scatto-{product_version}-{target}-{}",
        crate::sha256(&identity)
    )
}

fn bundle_package(target: &str, product_version: &str, source_commit: &str) -> SpdxPackage {
    SpdxPackage {
        spdxid: BUNDLE_SPDXID.to_owned(),
        name: "scatto".to_owned(),
        version_info: Some(product_version.to_owned()),
        supplier: NOASSERTION,
        download_location: NOASSERTION.to_owned(),
        files_analyzed: false,
        license_concluded: NOASSERTION,
        license_declared: SCATTO_LICENSE.to_owned(),
        copyright_text: NOASSERTION,
        primary_package_purpose: "APPLICATION",
        source_info: Some(format!(
            "Scatto host toolchain release bundle for {target} built from source commit {source_commit}"
        )),
        checksums: Vec::new(),
        external_refs: Vec::new(),
        comment: None,
    }
}

fn vendored_package(asset: &VendoredPsl, spdxid: String) -> SpdxPackage {
    SpdxPackage {
        spdxid,
        name: PUBLIC_SUFFIX_LIST_NAME.to_owned(),
        version_info: Some(asset.commit.clone()),
        supplier: NOASSERTION,
        download_location: format!("{}/tree/{}", asset.source, asset.commit),
        files_analyzed: false,
        license_concluded: NOASSERTION,
        license_declared: "MPL-2.0".to_owned(),
        copyright_text: NOASSERTION,
        primary_package_purpose: "FILE",
        source_info: Some(format!(
            "Vendored asset {}; provenance record {}; license text {} (SHA-256 {})",
            asset.path, PUBLIC_SUFFIX_LIST_README, PUBLIC_SUFFIX_LIST_LICENSE, asset.license_sha256
        )),
        checksums: vec![SpdxChecksum {
            algorithm: "SHA256",
            checksum_value: asset.sha256.clone(),
        }],
        external_refs: Vec::new(),
        comment: Some(
            "Embedded in the optional network adapter. No independent NOTICE/COPYRIGHT text is \
             bundled for this asset, so notice completeness remains unresolved."
                .to_owned(),
        ),
    }
}

type LockChecksumKey = (String, String, Option<String>);

fn lock_checksums(lock: &CargoLock) -> Result<BTreeMap<LockChecksumKey, String>, ReleaseError> {
    let mut checksums = BTreeMap::new();
    for package in &lock.package {
        let Some(checksum) = &package.checksum else {
            continue;
        };
        let key = (
            package.name.clone(),
            package.version.clone(),
            package.source.clone(),
        );
        use std::collections::btree_map::Entry;
        match checksums.entry(key) {
            Entry::Vacant(entry) => {
                entry.insert(checksum.clone());
            }
            Entry::Occupied(entry) if entry.get() == checksum => {}
            Entry::Occupied(entry) => {
                return Err(ReleaseError::new(format!(
                    "Cargo.lock has conflicting checksums for {}@{} from {}: {} and {}",
                    package.name,
                    package.version,
                    package.source.as_deref().unwrap_or("a local source"),
                    entry.get(),
                    checksum
                )));
            }
        }
    }
    Ok(checksums)
}

fn spdx_id_for(
    package: &CargoPackage,
    used: &mut BTreeSet<String>,
) -> Result<String, ReleaseError> {
    let base = format!(
        "SPDXRef-Package-{}-{}",
        sanitize_id(&package.name),
        sanitize_id(&package.version)
    );
    if used.insert(base.clone()) {
        return Ok(base);
    }
    let identity = format!(
        "{}\u{0}{}\u{0}{}",
        package.name,
        package.version,
        package.source.as_deref().unwrap_or("")
    );
    let digest = crate::sha256(identity.as_bytes());
    let disambiguated = format!("{base}-{}", &digest[..8]);
    if !used.insert(disambiguated.clone()) {
        return Err(ReleaseError::new(format!(
            "duplicate SPDX package identity {}@{}",
            package.name, package.version
        )));
    }
    Ok(disambiguated)
}

fn sanitize_id(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    for character in value.chars() {
        if character.is_ascii_alphanumeric() || character == '.' || character == '-' {
            output.push(character);
        } else {
            output.push('-');
        }
    }
    if output.is_empty() {
        output.push_str("unknown");
    }
    output
}

fn declared_license(
    package: &CargoPackage,
    license_noassertion: &mut Vec<String>,
) -> (String, Option<String>) {
    let declared = package
        .license
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    match declared {
        Some(value) if is_spdx_expression(value) => (value.to_owned(), None),
        Some(value) => {
            license_noassertion.push(format!("{}@{}: {value}", package.name, package.version));
            (
                NOASSERTION.to_owned(),
                Some(format!(
                    "Cargo declares license `{value}`, which is not a valid SPDX license \
                     expression; licenseDeclared is NOASSERTION and no license is inferred."
                )),
            )
        }
        None => {
            license_noassertion.push(format!("{}@{}: <missing>", package.name, package.version));
            (
                NOASSERTION.to_owned(),
                Some(
                    "Cargo metadata has no license field; licenseDeclared is NOASSERTION \
                     and no license is inferred."
                        .to_owned(),
                ),
            )
        }
    }
}

fn download_location(package: &CargoPackage, metadata: &CargoMetadata) -> (String, Option<String>) {
    match package.source.as_deref() {
        None => {
            let relative = Path::new(&package.manifest_path)
                .strip_prefix(&metadata.workspace_root)
                .ok()
                .and_then(|path| path.parent())
                .map(|path| {
                    path.to_string_lossy()
                        .replace(std::path::MAIN_SEPARATOR, "/")
                })
                .filter(|path| !path.is_empty());
            let source_info = relative.map(|path| format!("Cargo workspace member at {path}"));
            (NOASSERTION.to_owned(), source_info)
        }
        Some(source) if source.starts_with("registry+") => {
            let registry = &source["registry+".len()..];
            let location = if registry.contains("crates.io-index") {
                format!(
                    "https://crates.io/api/v1/crates/{}/{}/download",
                    package.name, package.version
                )
            } else {
                NOASSERTION.to_owned()
            };
            (location, Some(format!("Cargo registry {registry}")))
        }
        Some(source) => (source.to_owned(), Some(format!("Cargo source {source}"))),
    }
}

fn root_package_id(
    metadata: &CargoMetadata,
    ids: &BTreeMap<String, String>,
    name: &str,
) -> Result<String, ReleaseError> {
    let matches = metadata
        .packages
        .iter()
        .filter(|package| package.name == name && package.source.is_none())
        .collect::<Vec<_>>();
    match matches.as_slice() {
        [package] => ids.get(&package.id).cloned().ok_or_else(|| {
            ReleaseError::new(format!("release root package {name} has no SPDX identity"))
        }),
        [] => Err(ReleaseError::new(format!(
            "release root package {name} is missing from Cargo metadata"
        ))),
        _ => Err(ReleaseError::new(format!(
            "release root package {name} is ambiguous in Cargo metadata"
        ))),
    }
}

fn purl_escape(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_' | b'~') {
            output.push(byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(output, "%{byte:02X}");
        }
    }
    output
}

pub(crate) fn validate_created(value: &str) -> Result<(), ReleaseError> {
    let bytes = value.as_bytes();
    let digits = |start: usize, end: usize| {
        bytes
            .get(start..end)
            .is_some_and(|slice| slice.iter().all(u8::is_ascii_digit))
    };
    let shape = bytes.len() == 20
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[10] == b'T'
        && bytes[13] == b':'
        && bytes[16] == b':'
        && bytes[19] == b'Z';
    if !shape
        || !digits(0, 4)
        || !digits(5, 7)
        || !digits(8, 10)
        || !digits(11, 13)
        || !digits(14, 16)
        || !digits(17, 19)
    {
        return Err(ReleaseError::new(format!(
            "SPDX created timestamp must be UTC `YYYY-MM-DDTHH:MM:SSZ`, found `{value}`"
        )));
    }
    let number = |start: usize, end: usize| {
        value[start..end]
            .parse::<u32>()
            .expect("validated decimal digits")
    };
    let (month, day, hour, minute, second) = (
        number(5, 7),
        number(8, 10),
        number(11, 13),
        number(14, 16),
        number(17, 19),
    );
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return Err(ReleaseError::new(format!(
            "SPDX created timestamp is out of range: `{value}`"
        )));
    }
    Ok(())
}

fn git_commit_seconds(source_root: &Path, source_commit: &str) -> Result<u64, ReleaseError> {
    let output = Command::new("git")
        .arg("-C")
        .arg(source_root)
        .args(["log", "-1", "--format=%ct", source_commit])
        .output()
        .map_err(|error| {
            ReleaseError::new(format!(
                "SPDX created timestamp is unavailable: pass --sbom-created, set \
                 SOURCE_DATE_EPOCH, or provide git ({error})"
            ))
        })?;
    if !output.status.success() {
        return Err(ReleaseError::new(format!(
            "SPDX created timestamp is unavailable: source commit {source_commit} is not \
             resolvable in {}. Pass --sbom-created or set SOURCE_DATE_EPOCH",
            source_root.display()
        )));
    }
    String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse::<u64>()
        .map_err(|_| {
            ReleaseError::new("git returned a non-numeric commit timestamp; pass --sbom-created")
        })
}

fn utc_from_unix_seconds(seconds: u64) -> String {
    let days = (seconds / 86_400) as i64;
    let remainder = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        remainder / 3_600,
        (remainder % 3_600) / 60,
        remainder % 60
    )
}

fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let shifted = days_since_epoch + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_prime + 2) / 5 + 1) as u32;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

pub(crate) fn is_spdx_expression(value: &str) -> bool {
    let Ok(expression) = spdx::Expression::parse(value) else {
        return false;
    };
    // This document does not emit `extractedLicensingInfos` or
    // `externalDocumentRefs`, so LicenseRef terms cannot be represented
    // truthfully. The caller records them as NOASSERTION with the raw value.
    expression
        .requirements()
        .all(|requirement| requirement.req.license.id().is_some())
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::{CargoMetadata, CargoPackage, CargoResolve};

    pub(crate) fn metadata(packages: Vec<CargoPackage>, workspace_root: String) -> CargoMetadata {
        CargoMetadata {
            packages,
            resolve: CargoResolve { nodes: Vec::new() },
            workspace_root,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_emittable_spdx_expressions_are_accepted() {
        for valid in [
            "MIT",
            "MIT OR Apache-2.0",
            "Apache-2.0 WITH LLVM-exception",
            "(MIT OR Apache-2.0) AND Unicode-3.0",
            "MIT OR Apache-2.0 OR (BSD-3-Clause AND ISC)",
        ] {
            assert!(is_spdx_expression(valid), "{valid} should be emittable");
        }
        for invalid in [
            "",
            "MIT/Apache-2.0",
            "Apache-2.0 / MIT",
            "MIT OR",
            "AND MIT",
            "(MIT OR Apache-2.0",
            "MIT WITH",
            "MIT Apache-2.0",
            "LicenseRef-Scattered",
            "DocumentRef-spdx:LicenseRef-Custom",
        ] {
            assert!(
                !is_spdx_expression(invalid),
                "{invalid} should not be emittable"
            );
        }
    }

    #[test]
    fn timestamps_are_strict_and_are_derived_in_utc() {
        assert!(validate_created("2026-11-29T12:34:56Z").is_ok());
        assert!(validate_created("2026-11-29 12:34:56").is_err());
        assert!(validate_created("2026-13-01T00:00:00Z").is_err());
        assert_eq!(utc_from_unix_seconds(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc_from_unix_seconds(1_767_225_600), "2026-01-01T00:00:00Z");
    }

    #[test]
    fn lockfile_merge_keeps_same_name_version_from_distinct_sources() {
        let registry_a = "registry+https://registry-a.example/index";
        let registry_b = "registry+https://registry-b.example/index";
        let mut destination = CargoLock {
            package: vec![CargoLockPackage {
                name: "shared-crate".to_owned(),
                version: "1.2.3".to_owned(),
                source: Some(registry_a.to_owned()),
                checksum: Some("a".repeat(64)),
            }],
        };
        let addition = CargoLock {
            package: vec![CargoLockPackage {
                name: "shared-crate".to_owned(),
                version: "1.2.3".to_owned(),
                source: Some(registry_b.to_owned()),
                checksum: Some("b".repeat(64)),
            }],
        };

        merge_lockfile(&mut destination, addition).expect("distinct package sources are retained");

        assert_eq!(destination.package.len(), 2);
        let checksums = lock_checksums(&destination).expect("source-specific checksums");
        assert_eq!(checksums.len(), 2);
        assert_eq!(
            checksums.get(&(
                "shared-crate".to_owned(),
                "1.2.3".to_owned(),
                Some(registry_a.to_owned()),
            )),
            Some(&"a".repeat(64))
        );
        assert_eq!(
            checksums.get(&(
                "shared-crate".to_owned(),
                "1.2.3".to_owned(),
                Some(registry_b.to_owned()),
            )),
            Some(&"b".repeat(64))
        );
    }

    #[test]
    fn lockfile_merge_rejects_conflicting_checksum_for_same_source_identity() {
        let source = Some("registry+https://registry.example/index".to_owned());
        let mut destination = CargoLock {
            package: vec![CargoLockPackage {
                name: "shared-crate".to_owned(),
                version: "1.2.3".to_owned(),
                source: source.clone(),
                checksum: Some("a".repeat(64)),
            }],
        };
        let addition = CargoLock {
            package: vec![CargoLockPackage {
                name: "shared-crate".to_owned(),
                version: "1.2.3".to_owned(),
                source,
                checksum: Some("b".repeat(64)),
            }],
        };

        assert!(merge_lockfile(&mut destination, addition).is_err());
        assert_eq!(destination.package.len(), 1);
    }

    fn fixture_metadata() -> CargoMetadata {
        CargoMetadata {
            packages: vec![
                CargoPackage {
                    id: "path+file:///workspace/scatto-cli#0.1.0".to_owned(),
                    name: "scatto-cli".to_owned(),
                    version: "0.1.0".to_owned(),
                    license: Some("MIT OR Apache-2.0".to_owned()),
                    license_file: None,
                    source: None,
                    manifest_path: "/workspace/scatto-cli/Cargo.toml".to_owned(),
                },
                CargoPackage {
                    id: "path+file:///workspace/scatto-runtime#0.1.0".to_owned(),
                    name: "scatto-runtime".to_owned(),
                    version: "0.1.0".to_owned(),
                    license: None,
                    license_file: None,
                    source: None,
                    manifest_path: "/workspace/scatto-runtime/Cargo.toml".to_owned(),
                },
                CargoPackage {
                    id: "registry+https://github.com/rust-lang/crates.io-index#bitflags@1.3.2"
                        .to_owned(),
                    name: "bitflags".to_owned(),
                    version: "1.3.2".to_owned(),
                    license: Some("MIT/Apache-2.0".to_owned()),
                    license_file: None,
                    source: Some(
                        "registry+https://github.com/rust-lang/crates.io-index".to_owned(),
                    ),
                    manifest_path: "/cargo/bitflags-1.3.2/Cargo.toml".to_owned(),
                },
            ],
            resolve: CargoResolve {
                nodes: vec![
                    CargoNode {
                        id: "path+file:///workspace/scatto-cli#0.1.0".to_owned(),
                        deps: vec![CargoNodeDep {
                            pkg: "registry+https://github.com/rust-lang/crates.io-index#bitflags@1.3.2"
                                .to_owned(),
                        }],
                    },
                    CargoNode {
                        id: "path+file:///workspace/scatto-runtime#0.1.0".to_owned(),
                        deps: Vec::new(),
                    },
                    CargoNode {
                        id: "registry+https://github.com/rust-lang/crates.io-index#bitflags@1.3.2"
                            .to_owned(),
                        deps: Vec::new(),
                    },
                ],
            },
            workspace_root: "/workspace".to_owned(),
        }
    }

    fn fixture_lock() -> CargoLock {
        CargoLock {
            package: vec![CargoLockPackage {
                name: "bitflags".to_owned(),
                version: "1.3.2".to_owned(),
                source: Some("registry+https://github.com/rust-lang/crates.io-index".to_owned()),
                checksum: Some("a".repeat(64)),
            }],
        }
    }

    fn fixture_document() -> GeneratedSbom {
        build(
            &fixture_metadata(),
            &fixture_lock(),
            "aarch64-apple-darwin",
            "0.1.0",
            &"b".repeat(40),
            "2026-11-29T00:00:00Z",
            &[],
        )
        .expect("build fixture document")
    }

    fn fixture_metadata_with_adapter() -> CargoMetadata {
        let mut metadata = fixture_metadata();
        let id = "path+file:///workspace/scatto-net-adapter#0.1.0".to_owned();
        metadata.packages.push(CargoPackage {
            id: id.clone(),
            name: "scatto-net-adapter".to_owned(),
            version: "0.1.0".to_owned(),
            license: Some("MIT OR Apache-2.0".to_owned()),
            license_file: None,
            source: None,
            manifest_path: "/workspace/scatto-net-adapter/Cargo.toml".to_owned(),
        });
        metadata.resolve.nodes.push(CargoNode {
            id,
            deps: Vec::new(),
        });
        metadata.workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .to_string_lossy()
            .into_owned();
        metadata
    }

    fn fixture_document_with_adapter() -> GeneratedSbom {
        build(
            &fixture_metadata_with_adapter(),
            &fixture_lock(),
            "aarch64-apple-darwin",
            "0.1.0",
            &"b".repeat(40),
            "2026-11-29T00:00:00Z",
            &["scatto-net-adapter"],
        )
        .expect("build fixture adapter SBOM")
    }

    #[test]
    fn vendored_psl_provenance_matches_asset_and_official_license_text() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let asset = read_public_suffix_list(&root)
            .expect("validate vendored PSL provenance")
            .expect("vendored PSL must exist");
        assert_eq!(asset.commit, "38e0f384d199f2c98b7417f699adfbe1df144e49");
        assert_eq!(
            asset.sha256,
            "fae00e78fd8220aff6b470d9f5504627712405712ae6122fa83cb6bd0c80406b"
        );
        assert_eq!(
            asset.license_sha256,
            "3f3d9e0024b1921b067d6f7f88deb4a60cbe7a78e76c64e3f1d7fc3b779b9d04"
        );
        assert!(
            asset
                .license_text
                .starts_with(b"Mozilla Public License Version 2.0\n")
        );
    }

    #[test]
    fn optional_adapter_sbom_includes_vendored_psl_without_license_conclusions() {
        let generated = fixture_document_with_adapter();
        let document: serde_json::Value =
            serde_json::from_slice(&generated.bytes).expect("SPDX JSON");
        assert_eq!(generated.packages, 6);
        let psl = document["packages"]
            .as_array()
            .expect("package array")
            .iter()
            .find(|package| package["name"] == PUBLIC_SUFFIX_LIST_NAME)
            .expect("vendored PSL component");
        assert_eq!(psl["licenseDeclared"], "MPL-2.0");
        assert_eq!(psl["licenseConcluded"], NOASSERTION);
        assert_eq!(psl["copyrightText"], NOASSERTION);
        assert_eq!(psl["primaryPackagePurpose"], "FILE");
        assert_eq!(
            psl["checksums"][0]["checksumValue"],
            "fae00e78fd8220aff6b470d9f5504627712405712ae6122fa83cb6bd0c80406b"
        );
    }

    #[test]
    fn document_is_deterministic_and_records_unknown_licenses() {
        let first = fixture_document();
        let second = fixture_document();
        assert_eq!(first.bytes, second.bytes);
        assert_eq!(first.packages, 4);
        assert_eq!(
            first.license_noassertion,
            vec![
                "bitflags@1.3.2: MIT/Apache-2.0".to_owned(),
                "scatto-runtime@0.1.0: <missing>".to_owned()
            ]
        );
        let document: serde_json::Value = serde_json::from_slice(&first.bytes).expect("SPDX JSON");
        assert_eq!(document["spdxVersion"], "SPDX-2.3");
        assert_eq!(document["dataLicense"], "CC0-1.0");
        assert_eq!(
            document["creationInfo"]["licenseListVersion"],
            spdx::identifiers::VERSION,
            "the exact SPDX list used for validation is identified"
        );
        let packages = document["packages"].as_array().expect("packages");
        let bitflags = packages
            .iter()
            .find(|package| package["name"] == "bitflags")
            .expect("bitflags package");
        assert_eq!(bitflags["licenseDeclared"], "NOASSERTION");
        assert_eq!(bitflags["licenseConcluded"], "NOASSERTION");
        assert_eq!(bitflags["checksums"][0]["checksumValue"], "a".repeat(64));
        assert_eq!(
            bitflags["externalRefs"][0]["referenceLocator"],
            "pkg:cargo/bitflags@1.3.2"
        );
        assert!(
            bitflags["comment"]
                .as_str()
                .expect("comment")
                .contains("MIT/Apache-2.0")
        );
        let relationships = document["relationships"].as_array().expect("relationships");
        let mut sorted = relationships.clone();
        sorted.sort_by(|left, right| {
            (
                left["spdxElementId"].as_str(),
                left["relationshipType"].as_str(),
                left["relatedSpdxElement"].as_str(),
            )
                .cmp(&(
                    right["spdxElementId"].as_str(),
                    right["relationshipType"].as_str(),
                    right["relatedSpdxElement"].as_str(),
                ))
        });
        assert_eq!(relationships, &sorted);
    }

    #[test]
    fn document_namespace_changes_with_adapter_selection_and_lock_identity() {
        let lock = fixture_lock();
        let base = document_namespace(
            "aarch64-apple-darwin",
            "0.1.0",
            &"b".repeat(40),
            "2026-11-29T00:00:00Z",
            &lock,
            &[],
        );
        let sqlite = document_namespace(
            "aarch64-apple-darwin",
            "0.1.0",
            &"b".repeat(40),
            "2026-11-29T00:00:00Z",
            &lock,
            &["scatto-sqlite-adapter"],
        );
        assert_ne!(
            base, sqlite,
            "optional adapter changes the document identity"
        );
        assert_eq!(
            sqlite,
            document_namespace(
                "aarch64-apple-darwin",
                "0.1.0",
                &"b".repeat(40),
                "2026-11-29T00:00:00Z",
                &lock,
                &["scatto-sqlite-adapter"],
            ),
            "same locked components keep a deterministic namespace"
        );

        let changed_lock = CargoLock {
            package: vec![CargoLockPackage {
                name: "bitflags".to_owned(),
                version: "1.3.2".to_owned(),
                source: Some("registry+https://github.com/rust-lang/crates.io-index".to_owned()),
                checksum: Some("f".repeat(64)),
            }],
        };
        let changed = document_namespace(
            "aarch64-apple-darwin",
            "0.1.0",
            &"b".repeat(40),
            "2026-11-29T00:00:00Z",
            &changed_lock,
            &[],
        );
        assert_ne!(
            base, changed,
            "lock identity changes the document namespace"
        );
    }

    #[test]
    fn unknown_identifiers_and_unresolved_license_refs_become_noassertion() {
        let mut package = fixture_metadata()
            .packages
            .into_iter()
            .find(|package| package.name == "bitflags")
            .expect("bitflags fixture package");
        for raw in [
            "MadeUp-1.0",
            "MIT WITH MadeUp-exception",
            "LicenseRef-Scattered",
            "DocumentRef-spdx:LicenseRef-Custom",
        ] {
            package.license = Some(raw.to_owned());
            let mut unresolved = Vec::new();
            let (declared, comment) = declared_license(&package, &mut unresolved);
            assert_eq!(declared, NOASSERTION, "{raw}");
            assert!(unresolved.iter().any(|entry| entry.contains(raw)), "{raw}");
            assert!(comment.is_some(), "{raw}");
        }
    }

    #[test]
    fn document_matches_the_pinned_spdx_2_3_1_schema() {
        // Official SPDX 2.3.1 JSON schema, fetched from
        // https://raw.githubusercontent.com/spdx/spdx-spec/support/2.3/schemas/spdx-schema.json
        // and pinned below by SHA-256.
        let schema_path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/spdx-2.3.1-schema.json");
        let schema_bytes = fs::read(&schema_path).expect("read SPDX schema");
        assert_eq!(
            crate::sha256(&schema_bytes),
            "4126dc29f15e92feec92e9622f4939131ad58b125d6f578aa93e980a6e6f3212",
            "SPDX schema fixture must stay pinned to the official 2.3.1 schema"
        );
        let schema: serde_json::Value = serde_json::from_slice(&schema_bytes).expect("schema JSON");
        let validator = jsonschema::validator_for(&schema).expect("compile SPDX schema");
        for generated in [fixture_document(), fixture_document_with_adapter()] {
            let document: serde_json::Value =
                serde_json::from_slice(&generated.bytes).expect("SPDX JSON");
            let errors = validator
                .iter_errors(&document)
                .map(|error| error.to_string())
                .collect::<Vec<_>>();
            assert!(
                errors.is_empty(),
                "SPDX document does not match the 2.3.1 schema:\n{}",
                errors.join("\n")
            );
        }
    }

    #[test]
    #[ignore = "reads the real workspace lockfile and cargo metadata"]
    fn real_workspace_inventory_is_valid() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let metadata = read_metadata(&root, crate::host_target()).expect("cargo metadata");
        let lock = read_lockfile(&root).expect("Cargo.lock");
        let generated = build(
            &metadata,
            &lock,
            crate::host_target(),
            "0.1.0",
            &"c".repeat(40),
            "2026-11-29T00:00:00Z",
            &["scatto-net-adapter", "scatto-http-server-adapter"],
        )
        .expect("generate workspace SBOM");
        println!(
            "workspace SBOM: {} packages, {} NOASSERTION licenses",
            generated.packages,
            generated.license_noassertion.len()
        );
        assert!(generated.packages > 200, "{}", generated.packages);
        assert!(
            generated
                .license_noassertion
                .iter()
                .any(|entry| entry.starts_with("bitflags@1.3.2: MIT/Apache-2.0")),
            "{:?}",
            generated.license_noassertion
        );
        let schema_path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/spdx-2.3.1-schema.json");
        let schema: serde_json::Value =
            serde_json::from_slice(&fs::read(schema_path).expect("read schema"))
                .expect("schema JSON");
        let validator = jsonschema::validator_for(&schema).expect("compile schema");
        let document: serde_json::Value =
            serde_json::from_slice(&generated.bytes).expect("SPDX JSON");
        let errors = validator
            .iter_errors(&document)
            .map(|error| error.to_string())
            .collect::<Vec<_>>();
        assert!(errors.is_empty(), "{}", errors.join("\n"));
    }
}
