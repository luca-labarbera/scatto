use std::collections::BTreeSet;
use std::env;
use std::error::Error;
use std::fmt;
use std::fs;
use std::io::{self, Cursor, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use flate2::read::GzDecoder;
use flate2::{Compression, GzBuilder};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

mod native_adapter;
mod notices;
mod outbox;
mod sbom;

pub const RELEASE_SCHEMA_VERSION: u32 = 3;
const MAX_COMPONENT_BYTES: u64 = 256 * 1024 * 1024;
const MAX_ARCHIVE_ENTRIES: usize = 4096;
const MAX_EXTRACTED_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Debug)]
pub struct ReleaseError {
    message: String,
}

impl ReleaseError {
    pub fn from_message(message: impl Into<String>) -> Self {
        Self::new(message)
    }

    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    fn io(operation: &str, path: &Path, source: io::Error) -> Self {
        Self::new(format!("{operation} {}: {source}", path.display()))
    }
}

impl fmt::Display for ReleaseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl Error for ReleaseError {}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CompilerMetadata {
    pub schema: u32,
    pub compiler: String,
    pub abi: String,
    pub edition: String,
    #[serde(rename = "std")]
    pub stdlib: String,
    pub target: String,
}

#[derive(Debug, Clone)]
pub struct PackageOptions {
    pub compiler: PathBuf,
    pub formatter: Option<PathBuf>,
    pub runtime: PathBuf,
    pub net_adapter: Option<PathBuf>,
    pub http_server_adapter: Option<PathBuf>,
    pub sqlite_adapter: Option<PathBuf>,
    pub compress_adapter: Option<PathBuf>,
    pub with_outbox: bool,
    pub source_root: PathBuf,
    pub output: PathBuf,
    pub source_commit: String,
    pub sbom_created: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SqliteAdapterMetadata {
    schema: u32,
    target: String,
    sqlite_abi: u64,
    archive_sha256: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ArchiveRecord {
    pub kind: String,
    pub file: String,
    pub sha256: String,
    pub bytes: u64,
    pub target: String,
    pub abi: String,
    pub root: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PackageOutcome {
    pub schema: u32,
    pub product: String,
    pub version: String,
    pub source_commit: String,
    pub compiler: CompilerMetadata,
    pub archives: Vec<ArchiveRecord>,
    pub sbom: SbomRecord,
    pub notices: NoticesRecord,
    pub manifest: PathBuf,
}

#[derive(Debug, Clone, Serialize)]
pub struct SbomRecord {
    pub file: String,
    pub format: String,
    pub sha256: String,
    pub bytes: u64,
    pub packages: usize,
    pub license_noassertion: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct NoticesRecord {
    pub file: String,
    pub sha256: String,
    pub bytes: u64,
    pub packages: usize,
    pub resolved: usize,
    pub unresolved: Vec<UnresolvedNoticeRecord>,
    pub complete: bool,
    pub license_texts: usize,
    pub notice_files: usize,
    pub bundled_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct UnresolvedNoticeRecord {
    pub package: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SmokeOutcome {
    pub schema: u32,
    pub status: String,
    pub archive: PathBuf,
    pub root: PathBuf,
    pub version: CompilerMetadata,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct ComponentRecord {
    path: String,
    sha256: String,
    bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
struct ToolchainManifest {
    schema: u32,
    kind: String,
    product: String,
    version: String,
    target: String,
    abi: String,
    edition: String,
    stdlib: String,
    source_commit: String,
    provenance: Provenance,
    components: Vec<ComponentRecord>,
    std_modules: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
struct TargetKitManifest {
    schema: u32,
    kind: String,
    target: String,
    abi: String,
    source_commit: String,
    provenance: Provenance,
    requirements: TargetRequirements,
    components: Vec<ComponentRecord>,
    std_modules: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
struct Provenance {
    source_commit: String,
    producer: String,
    signed: bool,
}

#[derive(Debug, Clone, Serialize)]
struct TargetRequirements {
    linker: String,
    platform: String,
    system_libraries: Vec<String>,
    notes: Vec<String>,
}

#[derive(Debug, Clone)]
struct ArchiveEntry {
    name: String,
    data: Vec<u8>,
    mode: u32,
    directory: bool,
}

struct ArchivePayloads<'a> {
    compiler: &'a [u8],
    formatter: Option<&'a [u8]>,
    runtime: &'a [u8],
    net_adapter: Option<&'a [u8]>,
    http_server_adapter: Option<&'a [u8]>,
    sqlite_adapter: Option<&'a [u8]>,
    compress_adapter: Option<&'a [u8]>,
    outbox: Option<&'a outbox::Distribution>,
    sbom: &'a [u8],
    notices: &'a notices::GeneratedNotices,
}

#[derive(Debug, Clone, Serialize)]
struct ReleaseManifest {
    schema: u32,
    product: String,
    version: String,
    source_commit: String,
    compiler: CompilerMetadata,
    archives: Vec<ArchiveRecord>,
    sbom: SbomRecord,
    notices: NoticesRecord,
}

pub fn host_target() -> &'static str {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        "aarch64-apple-darwin"
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        "x86_64-unknown-linux-gnu"
    }
    #[cfg(not(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "linux", target_arch = "x86_64")
    )))]
    {
        "unsupported"
    }
}

pub fn package(options: &PackageOptions) -> Result<PackageOutcome, ReleaseError> {
    let output_parent = options
        .output
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    create_directory(output_parent)?;
    static STAGE_COUNTER: AtomicU64 = AtomicU64::new(0);
    let stage = output_parent.join(format!(
        ".scatto-release-stage-{}-{}",
        std::process::id(),
        STAGE_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&stage).map_err(|error| {
        ReleaseError::new(format!(
            "create release staging directory {}: {error}",
            stage.display()
        ))
    })?;
    let mut cleanup = StagingDirectory(Some(stage.clone()));
    let mut staged_options = options.clone();
    staged_options.output = stage.clone();
    let mut outcome = package_into(&staged_options)?;
    publish_staged_directory(&stage, &options.output)?;
    outcome.manifest = options.output.join("release-manifest.json");
    cleanup.0 = None;
    Ok(outcome)
}

struct StagingDirectory(Option<PathBuf>);

impl Drop for StagingDirectory {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = fs::remove_dir_all(path);
        }
    }
}

fn publish_staged_directory(stage: &Path, output: &Path) -> Result<(), ReleaseError> {
    let mut files = Vec::new();
    collect_staged_files(stage, stage, &mut files)?;
    if files.is_empty() {
        return Err(ReleaseError::new("release staging directory is empty"));
    }
    let output_existed = output.exists();
    create_directory(output)?;
    for (relative, _) in &files {
        let destination = output.join(relative);
        if destination.exists() {
            if !output_existed {
                let _ = fs::remove_dir(output);
            }
            return Err(ReleaseError::new(format!(
                "release output already contains {}; choose an empty output directory",
                destination.display()
            )));
        }
    }
    let mut published = Vec::new();
    for (relative, source) in files {
        let destination = output.join(&relative);
        if let Some(parent) = destination.parent()
            && let Err(error) = fs::create_dir_all(parent)
        {
            cleanup_published(&published, output, !output_existed);
            return Err(ReleaseError::io(
                "create release output directory",
                parent,
                error,
            ));
        }
        if let Err(error) = fs::rename(&source, &destination) {
            cleanup_published(&published, output, !output_existed);
            return Err(ReleaseError::io(
                "publish release file",
                &destination,
                error,
            ));
        }
        published.push(destination);
    }
    Ok(())
}

fn collect_staged_files(
    root: &Path,
    directory: &Path,
    output: &mut Vec<(PathBuf, PathBuf)>,
) -> Result<(), ReleaseError> {
    let entries = fs::read_dir(directory)
        .map_err(|error| ReleaseError::io("read release staging directory", directory, error))?;
    for entry in entries {
        let entry =
            entry.map_err(|error| ReleaseError::new(format!("read staging entry: {error}")))?;
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path)
            .map_err(|error| ReleaseError::io("inspect staged release entry", &path, error))?;
        if metadata.file_type().is_dir() {
            collect_staged_files(root, &path, output)?;
        } else if metadata.file_type().is_file() {
            let relative = path
                .strip_prefix(root)
                .map_err(|error| ReleaseError::new(format!("invalid staged path: {error}")))?
                .to_path_buf();
            output.push((relative, path));
        } else {
            return Err(ReleaseError::new(format!(
                "staging output contains a non-file entry: {}",
                path.display()
            )));
        }
    }
    Ok(())
}

fn cleanup_published(paths: &[PathBuf], output: &Path, remove_output: bool) {
    for path in paths.iter().rev() {
        let _ = fs::remove_file(path);
    }
    if remove_output {
        let _ = fs::remove_dir_all(output);
    }
}

fn package_into(options: &PackageOptions) -> Result<PackageOutcome, ReleaseError> {
    validate_source_commit(&options.source_commit)?;
    if host_target() == "unsupported" {
        return Err(ReleaseError::new(
            "release packaging is supported only on aarch64-apple-darwin and x86_64-unknown-linux-gnu",
        ));
    }
    require_regular_file(&options.compiler, "compiler")?;
    require_regular_file(&options.runtime, "runtime archive")?;
    if options.runtime.file_name().and_then(|name| name.to_str())
        != Some(scatto_abi::RUNTIME_ARCHIVE_BASENAME)
    {
        return Err(ReleaseError::new(format!(
            "runtime archive must be named {}",
            scatto_abi::RUNTIME_ARCHIVE_BASENAME
        )));
    }

    let metadata = compiler_metadata(&options.compiler)?;
    validate_metadata(&metadata)?;
    let version = Version::parse(&metadata.compiler)
        .map_err(|error| ReleaseError::new(format!("compiler version is not semver: {error}")))?;
    let version = version.to_string();
    let target = metadata.target.clone();
    let abi = metadata.abi.clone();
    let compiler_bytes = read_component(&options.compiler)?;
    let formatter = options
        .formatter
        .as_deref()
        .map(|path| {
            require_regular_file(path, "Scatto formatter")?;
            read_component(path)
        })
        .transpose()?;
    let runtime_bytes = read_component(&options.runtime)?;
    let net_adapter = read_optional_adapter(
        options.net_adapter.as_deref(),
        scatto_abi::NET_ADAPTER_ARCHIVE_BASENAME,
        "network adapter archive",
    )?;
    let http_server_adapter = read_optional_adapter(
        options.http_server_adapter.as_deref(),
        scatto_abi::http_server::HTTP_SERVER_ADAPTER_ARCHIVE_BASENAME,
        "HTTP server adapter archive",
    )?;
    let sqlite_adapter = read_optional_adapter(
        options.sqlite_adapter.as_deref(),
        scatto_abi::sqlite::SQLITE_ADAPTER_ARCHIVE_BASENAME,
        "SQLite adapter archive",
    )?;
    if let Some(adapter) = sqlite_adapter.as_deref() {
        validate_sqlite_adapter_archive(
            options
                .sqlite_adapter
                .as_deref()
                .expect("adapter path is present"),
            adapter,
            &target,
        )?;
    }
    let compress_adapter = read_optional_adapter(
        options.compress_adapter.as_deref(),
        scatto_abi::compress::COMPRESS_ADAPTER_ARCHIVE_BASENAME,
        "compression adapter archive",
    )?;
    if let Some(bytes) = &compress_adapter {
        validate_compress_adapter(bytes, &target)?;
    }
    let outbox = if options.with_outbox {
        if sqlite_adapter.is_none() {
            return Err(ReleaseError::new(
                "packaged outbox requires the SQLite adapter",
            ));
        }
        Some(outbox::Distribution::from_source(&options.source_root)?)
    } else {
        None
    };

    create_directory(&options.output)?;
    let toolchain_name = format!("scatto-{version}-{target}");
    let target_kit_name = format!("scatto-target-{target}-abi-{abi}-{version}");
    let toolchain_archive = format!("{toolchain_name}.tar.gz");
    let target_kit_archive = format!("{target_kit_name}.tar.gz");

    let created = sbom::resolve_created(
        options.sbom_created.as_deref(),
        &options.source_root,
        &options.source_commit,
    )?;
    let mut adapter_packages = Vec::new();
    if net_adapter.is_some() {
        adapter_packages.push("scatto-net-adapter");
    }
    if http_server_adapter.is_some() {
        adapter_packages.push("scatto-http-server-adapter");
    }
    if sqlite_adapter.is_some() {
        adapter_packages.push("scatto-sqlite-adapter");
    }
    if compress_adapter.is_some() {
        adapter_packages.push("scatto-compress-adapter");
    }
    let mut cargo_metadata = sbom::read_metadata(&options.source_root, &target)?;
    let mut cargo_lock = sbom::read_lockfile(&options.source_root)?;
    if sqlite_adapter.is_some() {
        let (sqlite_metadata, sqlite_lock) =
            sbom::read_sqlite_metadata(&options.source_root, &target)?;
        sbom::merge_metadata(&mut cargo_metadata, sqlite_metadata)?;
        sbom::merge_lockfile(&mut cargo_lock, sqlite_lock)?;
    }
    let generated_sbom = sbom::build(
        &cargo_metadata,
        &cargo_lock,
        &target,
        &version,
        &options.source_commit,
        &created,
        &adapter_packages,
    )?;
    let sbom = SbomRecord {
        file: sbom::SBOM_FILE_NAME.to_owned(),
        format: sbom::SBOM_FORMAT.to_owned(),
        sha256: sha256(&generated_sbom.bytes),
        bytes: generated_sbom.bytes.len() as u64,
        packages: generated_sbom.packages,
        license_noassertion: generated_sbom.license_noassertion.clone(),
    };
    let generated_notices = notices::generate(
        &cargo_metadata,
        &options.source_root,
        &target,
        &version,
        &options.source_commit,
    )?;
    let sbom_path = options.output.join(sbom::SBOM_FILE_NAME);
    write_atomic(&sbom_path, generated_sbom.bytes.clone())?;
    let notices_path = options.output.join(notices::NOTICES_FILE_NAME);
    write_atomic(&notices_path, generated_notices.bytes.clone())?;
    for text in &generated_notices.license_texts {
        let path = options.output.join(&text.path);
        if let Some(parent) = path.parent() {
            create_directory(parent)?;
        }
        write_atomic(&path, text.bytes.clone())?;
    }
    for file in &generated_notices.notice_files {
        let path = options.output.join(&file.path);
        if let Some(parent) = path.parent() {
            create_directory(parent)?;
        }
        write_atomic(&path, file.bytes.clone())?;
    }
    let notices = NoticesRecord {
        file: notices::NOTICES_FILE_NAME.to_owned(),
        sha256: sha256(&generated_notices.bytes),
        bytes: generated_notices.bytes.len() as u64,
        packages: generated_notices.packages,
        resolved: generated_notices.resolved,
        unresolved: generated_notices
            .unresolved
            .iter()
            .map(|entry| UnresolvedNoticeRecord {
                package: entry.package.clone(),
                reason: entry.reason.clone(),
            })
            .collect(),
        complete: generated_notices.unresolved.is_empty(),
        license_texts: generated_notices.license_texts.len(),
        notice_files: generated_notices.notice_files.len(),
        bundled_bytes: generated_notices.bundled_bytes,
    };

    let payloads = ArchivePayloads {
        compiler: &compiler_bytes,
        formatter: formatter.as_deref(),
        runtime: &runtime_bytes,
        net_adapter: net_adapter.as_deref(),
        http_server_adapter: http_server_adapter.as_deref(),
        sqlite_adapter: sqlite_adapter.as_deref(),
        compress_adapter: compress_adapter.as_deref(),
        outbox: outbox.as_ref(),
        sbom: &generated_sbom.bytes,
        notices: &generated_notices,
    };
    let toolchain_entries = toolchain_entries(options, &metadata, &toolchain_name, &payloads)?;
    let toolchain_path = options.output.join(&toolchain_archive);
    write_archive(&toolchain_path, &toolchain_entries)?;
    let toolchain_hash = sha256_file(&toolchain_path)?;
    write_sha256_sidecar(&options.output, &toolchain_archive, &toolchain_hash)?;

    let target_entries = target_kit_entries(options, &metadata, &target_kit_name, &payloads)?;
    let target_path = options.output.join(&target_kit_archive);
    write_archive(&target_path, &target_entries)?;
    let target_hash = sha256_file(&target_path)?;
    write_sha256_sidecar(&options.output, &target_kit_archive, &target_hash)?;

    let archives = vec![
        ArchiveRecord {
            kind: "toolchain".to_owned(),
            file: toolchain_archive,
            sha256: toolchain_hash,
            bytes: file_length(&toolchain_path)?,
            target: target.clone(),
            abi: abi.clone(),
            root: toolchain_name,
        },
        ArchiveRecord {
            kind: "target-kit".to_owned(),
            file: target_kit_archive,
            sha256: target_hash,
            bytes: file_length(&target_path)?,
            target,
            abi,
            root: target_kit_name,
        },
    ];
    let manifest = ReleaseManifest {
        schema: RELEASE_SCHEMA_VERSION,
        product: "scatto".to_owned(),
        version: version.clone(),
        source_commit: options.source_commit.clone(),
        compiler: metadata.clone(),
        archives: archives.clone(),
        sbom: sbom.clone(),
        notices: notices.clone(),
    };
    let manifest_path = options.output.join("release-manifest.json");
    write_atomic(
        &manifest_path,
        serde_json::to_vec_pretty(&manifest)
            .map_err(|error| ReleaseError::new(format!("serialize release manifest: {error}")))?,
    )?;

    Ok(PackageOutcome {
        schema: RELEASE_SCHEMA_VERSION,
        product: "scatto".to_owned(),
        version,
        source_commit: options.source_commit.clone(),
        compiler: metadata,
        archives,
        sbom,
        notices,
        manifest: manifest_path,
    })
}

pub fn smoke(archive: &Path, work_dir: &Path) -> Result<SmokeOutcome, ReleaseError> {
    require_regular_file(archive, "release archive")?;
    if work_dir == Path::new("/") {
        return Err(ReleaseError::new("smoke work directory cannot be the root"));
    }
    if work_dir.exists() {
        fs::remove_dir_all(work_dir)
            .map_err(|error| ReleaseError::io("remove old smoke directory", work_dir, error))?;
    }
    create_directory(work_dir)?;
    let work_dir = &fs::canonicalize(work_dir)
        .map_err(|error| ReleaseError::io("resolve smoke directory", work_dir, error))?;
    let root = fs::canonicalize(extract_archive(archive, work_dir)?)
        .map_err(|error| ReleaseError::io("resolve extracted root", work_dir, error))?;
    let compiler = root.join("bin/scatto");
    require_regular_file(&compiler, "extracted compiler")?;
    let metadata = compiler_metadata(&compiler)?;
    validate_metadata(&metadata)?;

    let project = work_dir.join("project");
    create_directory(&project.join("src"))?;
    fs::write(
        project.join("scatto.toml"),
        "[package]\nname = \"smoke\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n",
    )
    .map_err(|error| ReleaseError::io("write smoke manifest", &project, error))?;
    fs::write(
        project.join("src/main.sctt"),
        r#"import std.io
import std.json

fn main() -> Unit effects [Console] {
    let _ = match json.encode<Int>(42) {
        Ok(encoded) => io.print(encoded),
        Err(_) => io.print("encode-failed"),
    }
}
"#,
    )
    .map_err(|error| ReleaseError::io("write smoke source", &project, error))?;
    create_directory(&work_dir.join("home"))?;
    create_directory(&work_dir.join("tmp"))?;

    if root.join("bin/scatto-fmt").exists() {
        let format = run_clean(
            &compiler,
            &project,
            work_dir,
            &["fmt", "--engine", "scatto"],
        )?;
        require_success(&format, "packaged Scatto formatter")?;
        let verify = run_clean(
            &compiler,
            &project,
            work_dir,
            &["fmt", "--engine", "rust", "--check"],
        )?;
        require_success(&verify, "packaged formatter parity")?;
    }
    let check = run_clean(&compiler, &project, work_dir, &["check", "--json"])?;
    require_success(&check, "packaged check")?;
    let report: serde_json::Value = serde_json::from_slice(&check.stdout).map_err(|error| {
        ReleaseError::new(format!("packaged check returned invalid JSON: {error}"))
    })?;
    if report["success"] != true {
        return Err(ReleaseError::new(
            "packaged check did not report a successful project",
        ));
    }

    let build = run_clean(&compiler, &project, work_dir, &["build"])?;
    require_success(&build, "packaged build")?;
    let run = run_clean(&compiler, &project, work_dir, &["run"])?;
    require_success(&run, "packaged run")?;
    if run.stdout != b"42\n" {
        return Err(ReleaseError::new(format!(
            "packaged run produced {:?}, expected 42 newline",
            String::from_utf8_lossy(&run.stdout)
        )));
    }
    if !run.stderr.is_empty() {
        return Err(ReleaseError::new(format!(
            "packaged run wrote stderr: {}",
            String::from_utf8_lossy(&run.stderr)
        )));
    }

    if root
        .join("bin")
        .join(scatto_abi::http_server::HTTP_SERVER_ADAPTER_ARCHIVE_BASENAME)
        .is_file()
    {
        smoke_http_server(&compiler, work_dir)?;
    }

    if root
        .join("bin")
        .join(scatto_abi::NET_ADAPTER_ARCHIVE_BASENAME)
        .is_file()
    {
        smoke_http_client(&compiler, work_dir)?;
    }

    let sqlite_adapter = root
        .join("bin")
        .join(scatto_abi::sqlite::SQLITE_ADAPTER_ARCHIVE_BASENAME);
    if sqlite_adapter.is_file() {
        smoke_sqlite(&compiler, &root.join("bin"), work_dir)?;
    }
    if root
        .join("bin")
        .join(scatto_abi::compress::COMPRESS_ADAPTER_ARCHIVE_BASENAME)
        .is_file()
    {
        smoke_compress(&compiler, work_dir)?;
    }
    if root.join(outbox::INDEX_PATH).is_file() {
        outbox::smoke(&compiler, &root, work_dir)?;
    }
    native_adapter::smoke(&compiler, &metadata.target, work_dir)?;

    let doctor = run_clean(&compiler, &project, work_dir, &["doctor", "--json"])?;
    require_success(&doctor, "packaged doctor")?;
    let _: serde_json::Value = serde_json::from_slice(&doctor.stdout).map_err(|error| {
        ReleaseError::new(format!("packaged doctor returned invalid JSON: {error}"))
    })?;
    let version = run_clean(&compiler, &project, work_dir, &["--version", "--json"])?;
    require_success(&version, "packaged version")?;
    let reported: CompilerMetadata = serde_json::from_slice(&version.stdout).map_err(|error| {
        ReleaseError::new(format!("packaged version returned invalid JSON: {error}"))
    })?;
    validate_metadata(&reported)?;
    if reported.compiler != metadata.compiler
        || reported.abi != metadata.abi
        || reported.target != metadata.target
    {
        return Err(ReleaseError::new(
            "packaged compiler version changed between inspection and execution",
        ));
    }

    Ok(SmokeOutcome {
        schema: RELEASE_SCHEMA_VERSION,
        status: "ok".to_owned(),
        archive: archive.to_path_buf(),
        root,
        version: metadata,
    })
}

fn smoke_http_client(compiler: &Path, work_dir: &Path) -> Result<(), ReleaseError> {
    let port = free_loopback_port()?;
    let project = work_dir.join("http-client-project");
    create_directory(&project.join("src"))?;
    fs::write(project.join("scatto.toml"), format!(
        "[package]\nname = \"http_smoke\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[permissions]\nnetwork = [\"https://127.0.0.1:{port}\"]\n"
    )).map_err(|error| ReleaseError::io("write HTTP smoke manifest", &project, error))?;
    fs::write(project.join("src/main.sctt"), format!(
        "import std.http\nimport std.io\n\nasync fn fetch() -> Result<Unit, HttpError> effects [Network, Task] {{\n    let response = (await http.get(\"https://127.0.0.1:{port}\", http.options(1000, 0, 1024)))?\n    let _body = (await http.body_text(response, 1024))?\n    return Ok(())\n}}\nasync fn main() -> Unit effects [Console, Network, Task] {{\n    let outcome = await fetch()\n    let _status = match outcome {{\n        Ok(_) => io.print_int(1),\n        Err(HttpError.Connect) => io.print_int(42),\n        Err(_) => io.print_int(2),\n    }}\n}}\n"
    )).map_err(|error| ReleaseError::io("write HTTP smoke source", &project, error))?;
    let output = run_clean(compiler, &project, work_dir, &["run", "--allow", "network"])?;
    require_success(&output, "packaged HTTP run")?;
    if output.stdout != b"42\n" || !output.stderr.is_empty() {
        return Err(ReleaseError::new(format!(
            "packaged HTTP smoke expected a handled connection error; stdout={:?}, stderr={:?}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    Ok(())
}

fn smoke_compress(compiler: &Path, work_dir: &Path) -> Result<(), ReleaseError> {
    let project = work_dir.join("compress-project");
    create_directory(&project.join("src"))?;
    fs::write(
        project.join("scatto.toml"),
        "[package]\nname = \"compress_smoke\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n",
    )
    .map_err(|error| ReleaseError::io("write compression smoke manifest", &project, error))?;
    fs::write(
        project.join("src/main.sctt"),
        r#"import std.compress
import std.io
import std.text

fn round_trip() -> Result<Bool, CompressError> {
    let plain = text.to_utf8("bounded payload")
    let gzip = compress.gzip_compress(plain, 1024)?
    let zlib = compress.zlib_compress(plain, 1024)?
    let from_gzip = compress.gzip_decompress(gzip, 1024)?
    let from_zlib = compress.zlib_decompress(zlib, 1024)?
    return Ok(from_gzip == plain && from_zlib == plain)
}

fn main() -> Unit effects [Console] {
    let _ = match round_trip() {
        Ok(true) => io.print("compression-ok"),
        _ => io.print("compression-failed"),
    }
}
"#,
    )
    .map_err(|error| ReleaseError::io("write compression smoke source", &project, error))?;
    let output = run_clean(compiler, &project, work_dir, &["run"])?;
    require_success(&output, "packaged compression run")?;
    if output.stdout != b"compression-ok\n" || !output.stderr.is_empty() {
        return Err(ReleaseError::new(format!(
            "packaged compression smoke failed; stdout={:?}, stderr={:?}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    Ok(())
}

fn smoke_sqlite(compiler: &Path, bin_dir: &Path, work_dir: &Path) -> Result<(), ReleaseError> {
    let runtime_archive = bin_dir.join(scatto_abi::RUNTIME_ARCHIVE_BASENAME);
    let sqlite_adapter = bin_dir.join(scatto_abi::sqlite::SQLITE_ADAPTER_ARCHIVE_BASENAME);
    require_regular_file(&runtime_archive, "packaged runtime archive")?;
    require_regular_file(&sqlite_adapter, "packaged SQLite adapter archive")?;

    let project = work_dir.join("sqlite-project");
    let data = project.join("data");
    create_directory(&project.join("src"))?;
    create_directory(&data)?;
    fs::write(
        project.join("scatto.toml"),
        "[package]\nname = \"sqlite_smoke\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[permissions]\nfilesystem_read = [\"./data\"]\nfilesystem_write = [\"./data\"]\n",
    )
    .map_err(|error| ReleaseError::io("write SQLite smoke manifest", &project, error))?;
    fs::write(project.join("src/main.sctt"), SQLITE_SMOKE_SOURCE)
        .map_err(|error| ReleaseError::io("write SQLite smoke source", &project, error))?;

    let build = clean_command(compiler, &project, work_dir, &["build"])
        .env("SCATTO_RUNTIME_ARCHIVE", &runtime_archive)
        .env("SCATTO_SQLITE_ADAPTER_ARCHIVE", &sqlite_adapter)
        .output()
        .map_err(|error| ReleaseError::io("execute packaged SQLite build", compiler, error))?;
    require_success(&build, "packaged SQLite build")?;

    let executable = project.join("dist/program");
    require_regular_file(&executable, "packaged SQLite smoke executable")?;
    let data_root = fs::canonicalize(&data)
        .map_err(|error| ReleaseError::io("resolve SQLite smoke data directory", &data, error))?;
    let output = Command::new(&executable)
        .current_dir(&project)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", work_dir.join("home"))
        .env("TMPDIR", work_dir.join("tmp"))
        .env("LC_ALL", "C")
        .env("SCATTO_GC_STRESS", "1")
        .env("SCATTO_FS_READ_ROOT_COUNT", "1")
        .env("SCATTO_FS_READ_ROOT_0", &data_root)
        .env("SCATTO_FS_WRITE_ROOT_COUNT", "1")
        .env("SCATTO_FS_WRITE_ROOT_0", &data_root)
        .output()
        .map_err(|error| ReleaseError::io("execute packaged SQLite smoke", &executable, error))?;
    require_success(&output, "packaged SQLite run")?;
    if output.stdout != b"42\n42\nscatto-sqlite-ok\n" {
        return Err(ReleaseError::new(format!(
            "packaged SQLite run produced {:?}, expected 42, 42, and scatto-sqlite-ok",
            String::from_utf8_lossy(&output.stdout)
        )));
    }
    if !output.stderr.is_empty() {
        return Err(ReleaseError::new(format!(
            "packaged SQLite run wrote stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    Ok(())
}

const SQLITE_SMOKE_SOURCE: &str = r#"import std.array
import std.io
import std.sql
import std.sqlite

fn first_row(rows: Array<Array<SqlValue>>) -> Result<Array<SqlValue>, DbError> {
    return match array.get(rows, 0) {
        Some(row) => Ok(row),
        None => Err(DbError.NotFound),
    }
}

async fn pause_once() -> Unit {
    let mut iterations = 0
    while iterations < 1 {
        iterations = iterations + 1
    }
}

async fn run_database() -> Result<Unit, DbError> effects [Console, Database, FileRead, FileWrite, Task] {
    let connection = sqlite.open_readwrite("./data/smoke.sqlite")?
    using database = connection
    let empty: Array<SqlValue> = array.empty()
    let _created = sqlite.execute(database, "CREATE TABLE records (id INTEGER, label TEXT NOT NULL)", empty)?
    let id = array.push(empty, sql.int_value(42))
    let values = array.push(id, sql.text_value("scatto-sqlite-ok"))
    let _inserted = sqlite.execute(database, "INSERT INTO records VALUES (?1, ?2)", values)?

    let pending = pause_once()
    let _resumed = await pending

    let scalar_statement = sqlite.prepare(database, "SELECT ?1 + ?2")?
    using scalar_query = scalar_statement
    let scalar = sqlite.statement_query_int2(scalar_query, 40, 2)?
    if scalar != 42 { return Err(DbError.TypeMismatch) }

    let row_statement = sqlite.prepare(database, "SELECT id, label FROM records")?
    using row_query = row_statement
    let rows = sqlite.statement_query(row_query, empty)?
    let row = first_row(rows)?
    let empty_schema: Array<SqlKind> = array.empty()
    let integer_kind = array.push(empty_schema, sql.int_kind())
    let schema = array.push(integer_kind, sql.text_kind())
    let _validated = sql.validate_row(row, schema)?
    let id_result = match array.get(row, 0) {
        Some(value) => sql.as_int(value),
        None => Err(DbError.NotFound),
    }
    let actual_id = id_result?
    let label_result = match array.get(row, 1) {
        Some(value) => sql.as_text(value),
        None => Err(DbError.NotFound),
    }
    let label = label_result?
    if actual_id != 42 || label != "scatto-sqlite-ok" { return Err(DbError.TypeMismatch) }
    io.print_int(scalar)
    io.print_int(actual_id)
    io.print(label)
    return Ok(())
}

async fn main() -> Unit effects [Console, Database, FileRead, FileWrite, Task] {
    let pending = run_database()
    let outcome = await pending
    let _reported = match outcome {
        Ok(_) => (),
        Err(_) => io.print("sqlite: operation failed"),
    }
}
"#;

fn validate_source_commit(commit: &str) -> Result<(), ReleaseError> {
    if commit.len() != 40
        || !commit
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(ReleaseError::new(
            "source commit must be a full 40-character lowercase Git SHA",
        ));
    }
    Ok(())
}

fn require_regular_file(path: &Path, role: &str) -> Result<(), ReleaseError> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| ReleaseError::io(&format!("inspect {role}"), path, error))?;
    if !metadata.file_type().is_file() {
        return Err(ReleaseError::new(format!(
            "{role} must be a regular file: {}",
            path.display()
        )));
    }
    Ok(())
}

fn read_optional_adapter(
    path: Option<&Path>,
    expected_basename: &str,
    role: &str,
) -> Result<Option<Vec<u8>>, ReleaseError> {
    let Some(path) = path else {
        return Ok(None);
    };
    if path.file_name().and_then(|name| name.to_str()) != Some(expected_basename) {
        return Err(ReleaseError::new(format!(
            "{role} must be named {expected_basename}: {}",
            path.display()
        )));
    }
    require_regular_file(path, role)?;
    Ok(Some(read_component(path)?))
}

fn validate_compress_adapter(bytes: &[u8], target: &str) -> Result<(), ReleaseError> {
    use object::read::archive::ArchiveFile;
    use object::read::{Object, ObjectSymbol};
    use object::{Architecture, BinaryFormat, ObjectKind};

    let (format, architecture) = match target {
        "aarch64-apple-darwin" => (BinaryFormat::MachO, Architecture::Aarch64),
        "x86_64-unknown-linux-gnu" => (BinaryFormat::Elf, Architecture::X86_64),
        _ => {
            return Err(ReleaseError::new(format!(
                "unknown adapter target {target}"
            )));
        }
    };
    let invalid_archive =
        |error| ReleaseError::new(format!("invalid compression adapter archive: {error}"));
    let archive = ArchiveFile::parse(bytes).map_err(invalid_archive)?;
    if archive.is_thin() {
        return Err(ReleaseError::new(
            "compression adapter archive must be self-contained",
        ));
    }
    let required_symbols = [
        scatto_abi::compress::COMPRESS_ADAPTER_ABI_SYMBOL,
        scatto_abi::compress::COMPRESS_ADAPTER_CALL_SYMBOL,
    ];
    let mut missing: BTreeSet<_> = required_symbols.into_iter().collect();
    for member in archive.members() {
        let member = member.map_err(invalid_archive)?;
        let name = String::from_utf8_lossy(member.name());
        let object = object::File::parse(member.data(bytes).map_err(invalid_archive)?)
            .map_err(invalid_archive)?;
        if object.kind() != ObjectKind::Relocatable
            || object.format() != format
            || object.architecture() != architecture
        {
            return Err(ReleaseError::new(format!(
                "compression adapter member {name:?} is incompatible with {target}"
            )));
        }
        for symbol in object.symbols() {
            if !symbol.is_global() || !symbol.is_definition() {
                continue;
            }
            let Ok(name) = symbol.name() else { continue };
            let name = if format == BinaryFormat::MachO {
                name.strip_prefix('_').unwrap_or(name)
            } else {
                name
            };
            missing.remove(name);
        }
    }
    if let Some(symbol) = missing.first() {
        return Err(ReleaseError::new(format!(
            "compression adapter archive is missing the global ABI symbol {symbol}"
        )));
    }
    Ok(())
}

fn validate_sqlite_adapter_archive(
    archive_path: &Path,
    bytes: &[u8],
    target: &str,
) -> Result<(), ReleaseError> {
    const AR_MAGIC: &[u8; 8] = b"!<arch>\n";
    if bytes.get(..8) != Some(AR_MAGIC.as_slice()) {
        return Err(ReleaseError::new(
            "SQLite adapter must be a System V ar static archive (expected !<arch> header)",
        ));
    }
    let mut offset = 8usize;
    let mut objects = 0usize;
    let mut has_abi_symbol = false;
    while offset < bytes.len() {
        let header_end = offset
            .checked_add(60)
            .ok_or_else(|| ReleaseError::new("SQLite adapter archive size overflow"))?;
        let header = bytes.get(offset..header_end).ok_or_else(|| {
            ReleaseError::new("SQLite adapter archive has a truncated member header")
        })?;
        if &header[58..60] != b"`\n" {
            return Err(ReleaseError::new(
                "SQLite adapter archive has an invalid ar member header",
            ));
        }
        let size_text = std::str::from_utf8(&header[48..58])
            .map_err(|_| ReleaseError::new("SQLite adapter archive has an invalid member size"))?
            .trim();
        let member_size: usize = size_text
            .parse()
            .map_err(|_| ReleaseError::new("SQLite adapter archive has an invalid member size"))?;
        let data_start = header_end;
        let data_end = data_start
            .checked_add(member_size)
            .ok_or_else(|| ReleaseError::new("SQLite adapter archive size overflow"))?;
        let mut member = bytes
            .get(data_start..data_end)
            .ok_or_else(|| ReleaseError::new("SQLite adapter archive has a truncated member"))?;
        let raw_name = std::str::from_utf8(&header[..16])
            .unwrap_or_default()
            .trim();
        let name = if let Some(length) = raw_name.strip_prefix("#1/") {
            let name_length: usize = length.trim().parse().map_err(|_| {
                ReleaseError::new("SQLite adapter archive has an invalid BSD member name")
            })?;
            let extended_name =
                std::str::from_utf8(member.get(..name_length).ok_or_else(|| {
                    ReleaseError::new("SQLite adapter archive has a truncated BSD member name")
                })?)
                .map_err(|_| {
                    ReleaseError::new("SQLite adapter archive has an invalid BSD member name")
                })?
                .trim_end_matches('\0')
                .trim();
            member = member.get(name_length..).ok_or_else(|| {
                ReleaseError::new("SQLite adapter archive has a truncated BSD member name")
            })?;
            extended_name
        } else {
            raw_name
        };
        let is_index = matches!(name, "/" | "/SYM64/" | "//")
            || matches!(name.trim_end_matches('/'), "__.SYMDEF" | "__.SYMDEF SORTED")
            || name.trim_end_matches('/').starts_with("__.SYMDEF ");
        if !is_index {
            objects += 1;
            if !object_matches_target(member, target) {
                return Err(ReleaseError::new(format!(
                    "SQLite adapter archive contains an object incompatible with target {target}; rebuild the adapter for that target"
                )));
            }
            has_abi_symbol |= member
                .windows(scatto_abi::sqlite::SQLITE_ADAPTER_ABI_SYMBOL.len())
                .any(|window| window == scatto_abi::sqlite::SQLITE_ADAPTER_ABI_SYMBOL.as_bytes())
                || member
                    .windows(scatto_abi::sqlite::SQLITE_ADAPTER_ABI_SYMBOL.len() + 1)
                    .any(|window| {
                        window
                            == format!("_{}", scatto_abi::sqlite::SQLITE_ADAPTER_ABI_SYMBOL)
                                .as_bytes()
                    });
        }
        offset = data_end + (member_size & 1);
    }
    if objects == 0 {
        return Err(ReleaseError::new(
            "SQLite adapter archive contains no object files",
        ));
    }
    if !has_abi_symbol {
        return Err(ReleaseError::new(format!(
            "SQLite adapter archive does not export ABI marker {}; rebuild with SQLite adapter ABI v{}",
            scatto_abi::sqlite::SQLITE_ADAPTER_ABI_SYMBOL,
            scatto_abi::sqlite::SQLITE_ADAPTER_ABI_VERSION
        )));
    }
    let metadata_path = PathBuf::from(format!("{}.metadata.json", archive_path.display()));
    require_regular_file(&metadata_path, "SQLite adapter metadata")?;
    let metadata_bytes = read_component(&metadata_path)?;
    let metadata: SqliteAdapterMetadata =
        serde_json::from_slice(&metadata_bytes).map_err(|error| {
            ReleaseError::new(format!(
                "invalid SQLite adapter metadata {}: {error}",
                metadata_path.display()
            ))
        })?;
    if metadata.schema != 1 {
        return Err(ReleaseError::new(format!(
            "unsupported SQLite adapter metadata schema {}; expected 1",
            metadata.schema
        )));
    }
    if metadata.target != target {
        return Err(ReleaseError::new(format!(
            "SQLite adapter metadata target {} does not match compiler target {target}; rebuild the adapter for {target}",
            metadata.target
        )));
    }
    if metadata.sqlite_abi != scatto_abi::sqlite::SQLITE_ADAPTER_ABI_VERSION {
        return Err(ReleaseError::new(format!(
            "SQLite adapter metadata declares ABI {}; expected ABI {}",
            metadata.sqlite_abi,
            scatto_abi::sqlite::SQLITE_ADAPTER_ABI_VERSION
        )));
    }
    let actual_hash = sha256(bytes);
    if metadata.archive_sha256 != actual_hash {
        return Err(ReleaseError::new(format!(
            "SQLite adapter metadata checksum does not match archive {}",
            archive_path.display()
        )));
    }
    Ok(())
}

fn object_matches_target(bytes: &[u8], target: &str) -> bool {
    match target {
        "aarch64-apple-darwin" => {
            let Some(header) = bytes.get(..8) else {
                return false;
            };
            let (magic, cpu) = if header[..4] == [0xcf, 0xfa, 0xed, 0xfe] {
                (
                    u32::from_le_bytes(header[..4].try_into().unwrap()),
                    u32::from_le_bytes(header[4..8].try_into().unwrap()),
                )
            } else if header[..4] == [0xfe, 0xed, 0xfa, 0xcf] {
                (
                    u32::from_be_bytes(header[..4].try_into().unwrap()),
                    u32::from_be_bytes(header[4..8].try_into().unwrap()),
                )
            } else {
                return false;
            };
            magic == 0xfeed_facf && cpu == 0x0100_000c
        }
        "x86_64-unknown-linux-gnu" => {
            bytes.get(..6).is_some_and(|header| {
                header[..4] == [0x7f, b'E', b'L', b'F'] && header[4] == 2 && header[5] == 1
            }) && bytes.get(18..20).is_some_and(|machine| machine == [62, 0])
        }
        _ => false,
    }
}

fn compiler_metadata(compiler: &Path) -> Result<CompilerMetadata, ReleaseError> {
    let output = Command::new(compiler)
        .args(["--version", "--json"])
        .output()
        .map_err(|error| ReleaseError::io("execute compiler", compiler, error))?;
    require_success(&output, "compiler version")?;
    serde_json::from_slice(&output.stdout)
        .map_err(|error| ReleaseError::new(format!("invalid compiler version JSON: {error}")))
}

fn validate_metadata(metadata: &CompilerMetadata) -> Result<(), ReleaseError> {
    if metadata.schema != 1 {
        return Err(ReleaseError::new(format!(
            "unsupported compiler version schema {}",
            metadata.schema
        )));
    }
    Version::parse(&metadata.compiler)
        .map_err(|error| ReleaseError::new(format!("invalid compiler version: {error}")))?;
    if metadata.target != host_target() {
        return Err(ReleaseError::new(format!(
            "compiler target {} does not match packaging host {}",
            metadata.target,
            host_target()
        )));
    }
    if metadata.abi != scatto_abi::ABI_VERSION {
        return Err(ReleaseError::new(format!(
            "compiler ABI {} does not match scatto-abi {}",
            metadata.abi,
            scatto_abi::ABI_VERSION
        )));
    }
    if metadata.edition != "2026" || metadata.stdlib.is_empty() {
        return Err(ReleaseError::new(
            "compiler edition or standard-library version is unexpected",
        ));
    }
    Ok(())
}

fn require_success(output: &Output, operation: &str) -> Result<(), ReleaseError> {
    if output.status.success() {
        return Ok(());
    }
    Err(ReleaseError::new(format!(
        "{operation} failed with {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    )))
}

fn run_clean(
    compiler: &Path,
    project: &Path,
    work_dir: &Path,
    args: &[&str],
) -> Result<Output, ReleaseError> {
    clean_command(compiler, project, work_dir, args)
        .output()
        .map_err(|error| ReleaseError::io("execute packaged compiler", compiler, error))
}

fn clean_command(compiler: &Path, project: &Path, work_dir: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(compiler);
    command
        .args(args)
        .current_dir(project)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", work_dir.join("home"))
        .env("TMPDIR", work_dir.join("tmp"))
        .env("LC_ALL", "C");
    command
}

fn smoke_http_server(compiler: &Path, work_dir: &Path) -> Result<(), ReleaseError> {
    let port = free_loopback_port()?;
    let project = work_dir.join("server-project");
    create_directory(&project.join("src"))?;
    fs::write(
        project.join("scatto.toml"),
        format!(
            "[package]\nname = \"server_smoke\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[permissions]\nnetwork_listen = [\"127.0.0.1:{port}\"]\n"
        ),
    )
    .map_err(|error| ReleaseError::io("write server smoke manifest", &project, error))?;
    fs::write(
        project.join("src/main.sctt"),
        format!(
            "import std.http_server\n\
             import std.array as array\n\
             import std.io\n\n\
             async fn dispatch(route_id: Int, request: ServerRequest)\n\
                 -> Result<ServerAction, ServerError> effects [Task] {{\n\
                 let headers = array.empty<ServerHeader>()\n\
                 let response = (http_server.response(200, headers, http_server.body(request)))?\n\
                 if route_id == 2 {{\n\
                     return Ok(ServerAction.Stop(response))\n\
                 }}\n\
                 return Ok(ServerAction.Reply(response))\n\
             }}\n\n\
             async fn serve() -> Result<Unit, ServerError> effects [Network, Task] {{\n\
                 let options = (http_server.defaults({port}))?\n\
                 let routes = array.empty<ServerRoute>()\n\
                 let health = (http_server.route(ServerMethod.Get, \"/health\", 1))?\n\
                 let with_health = array.push(routes, health)\n\
                 let stop = (http_server.route(ServerMethod.Get, \"/stop\", 2))?\n\
                 let with_stop = array.push(with_health, stop)\n\
                 let server = (await http_server.start(options, with_stop))?\n\
                 let _ = (await http_server.run(server, dispatch))?\n\
                 return Ok(())\n\
             }}\n\n\
             async fn main() -> Unit effects [Console, Network, Task] {{\n\
                 let outcome = await serve()\n\
                 let _status = match outcome {{\n\
                     Ok(_) => io.print_int(0),\n\
                     Err(_) => io.print_int(1),\n\
                 }}\n\
                 return\n\
             }}\n"
        ),
    )
    .map_err(|error| ReleaseError::io("write server smoke source", &project, error))?;

    let mut child = clean_command(
        compiler,
        &project,
        work_dir,
        &["run", "--allow", "network_listen"],
    )
    .stdout(std::process::Stdio::piped())
    .stderr(std::process::Stdio::piped())
    .spawn()
    .map_err(|error| ReleaseError::io("start packaged server smoke", compiler, error))?;

    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match TcpStream::connect_timeout(
            &(Ipv4Addr::LOCALHOST, port).into(),
            Duration::from_millis(100),
        ) {
            Ok(mut stream) => {
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .map_err(|error| {
                        ReleaseError::io("set server smoke timeout", &project, error)
                    })?;
                stream
                    .write_all(b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
                    .map_err(|error| {
                        ReleaseError::io("write server smoke request", &project, error)
                    })?;
                let mut response = Vec::new();
                stream.read_to_end(&mut response).map_err(|error| {
                    ReleaseError::io("read server smoke response", &project, error)
                })?;
                let response = String::from_utf8_lossy(&response);
                if !response.starts_with("HTTP/1.1 200 OK\r\n") {
                    let _ = child.kill();
                    return Err(ReleaseError::new(format!(
                        "packaged server smoke returned an unexpected response: {response}"
                    )));
                }
                break;
            }
            Err(_) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(error) => {
                let _ = child.kill();
                return Err(ReleaseError::new(format!(
                    "packaged server smoke did not listen: {error}"
                )));
            }
        }
    }

    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
        .map_err(|error| ReleaseError::io("connect server smoke stop", &project, error))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|error| ReleaseError::io("set server smoke stop timeout", &project, error))?;
    stream
        .write_all(b"GET /stop HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
        .map_err(|error| ReleaseError::io("write server smoke stop", &project, error))?;
    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .map_err(|error| ReleaseError::io("read server smoke stop", &project, error))?;
    if !response.starts_with(b"HTTP/1.1 200 OK\r\n") {
        let _ = child.kill();
        return Err(ReleaseError::new("packaged server smoke stop failed"));
    }

    let output = child
        .wait_with_output()
        .map_err(|error| ReleaseError::io("wait for packaged server smoke", compiler, error))?;
    if !output.status.success() || output.stdout != b"0\n" {
        return Err(ReleaseError::new(format!(
            "packaged server smoke exited with {} and stdout {:?}",
            output.status,
            String::from_utf8_lossy(&output.stdout)
        )));
    }
    if !output.stderr.is_empty() {
        return Err(ReleaseError::new(format!(
            "packaged server smoke wrote stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    Ok(())
}

fn free_loopback_port() -> Result<u16, ReleaseError> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .map_err(|error| ReleaseError::new(format!("bind server smoke port: {error}")))?;
    listener
        .local_addr()
        .map(|address| address.port())
        .map_err(|error| ReleaseError::new(format!("inspect server smoke port: {error}")))
}

fn toolchain_entries(
    options: &PackageOptions,
    metadata: &CompilerMetadata,
    root: &str,
    payloads: &ArchivePayloads<'_>,
) -> Result<Vec<ArchiveEntry>, ReleaseError> {
    let mut entries = Vec::new();
    add_directory(&mut entries, root, "bin");
    add_directory(&mut entries, root, "docs");
    add_directory(&mut entries, root, "schemas");
    add_directory(&mut entries, root, "schemas/extensions");
    add_directory(&mut entries, root, "LICENSES");
    add_bytes(
        &mut entries,
        root,
        "bin/scatto",
        payloads.compiler.to_vec(),
        0o755,
    );
    add_bytes(
        &mut entries,
        root,
        "bin/libscatto_runtime.a",
        payloads.runtime.to_vec(),
        0o644,
    );
    if let Some(formatter) = payloads.formatter {
        add_bytes(
            &mut entries,
            root,
            "bin/scatto-fmt",
            formatter.to_vec(),
            0o755,
        );
    }
    if let Some(adapter) = payloads.net_adapter {
        add_bytes(
            &mut entries,
            root,
            &format!("bin/{}", scatto_abi::NET_ADAPTER_ARCHIVE_BASENAME),
            adapter.to_vec(),
            0o644,
        );
    }
    if let Some(adapter) = payloads.http_server_adapter {
        add_bytes(
            &mut entries,
            root,
            &format!(
                "bin/{}",
                scatto_abi::http_server::HTTP_SERVER_ADAPTER_ARCHIVE_BASENAME
            ),
            adapter.to_vec(),
            0o644,
        );
    }
    if let Some(adapter) = payloads.sqlite_adapter {
        add_bytes(
            &mut entries,
            root,
            &format!(
                "bin/{}",
                scatto_abi::sqlite::SQLITE_ADAPTER_ARCHIVE_BASENAME
            ),
            adapter.to_vec(),
            0o644,
        );
    }
    add_compression_archive(&mut entries, root, "bin", payloads.compress_adapter);
    if let Some(outbox) = payloads.outbox {
        outbox.add_entries(&mut entries, root);
    }
    add_source_file(
        &mut entries,
        options,
        root,
        "docs/GETTING-STARTED.md",
        "docs/26-getting-started.md",
        0o644,
    )?;
    add_source_file(
        &mut entries,
        options,
        root,
        "docs/RUNTIME-ABI.md",
        "docs/04-runtime-abi.md",
        0o644,
    )?;
    add_source_file(
        &mut entries,
        options,
        root,
        "docs/NATIVE-ADAPTER-INVENTORY.md",
        "docs/22-native-adapter-inventory.md",
        0o644,
    )?;
    add_tree(&mut entries, options, root, "schemas", Path::new("schemas"))?;
    add_source_file(
        &mut entries,
        options,
        root,
        "LICENSES/MIT.txt",
        "LICENSE-MIT",
        0o644,
    )?;
    add_source_file(
        &mut entries,
        options,
        root,
        "LICENSES/Apache-2.0.txt",
        "LICENSE-APACHE",
        0o644,
    )?;
    add_notice_entries(&mut entries, root, payloads.notices);
    let readme = release_readme(metadata, root, payloads.outbox.is_some());
    add_bytes(&mut entries, root, "README.md", readme.into_bytes(), 0o644);
    add_bytes(
        &mut entries,
        root,
        sbom::SBOM_FILE_NAME,
        payloads.sbom.to_vec(),
        0o644,
    );
    let components = component_records(root, &entries, "release.json")?;
    let manifest = ToolchainManifest {
        schema: RELEASE_SCHEMA_VERSION,
        kind: "toolchain".to_owned(),
        product: "scatto".to_owned(),
        version: metadata.compiler.clone(),
        target: metadata.target.clone(),
        abi: metadata.abi.clone(),
        edition: metadata.edition.clone(),
        stdlib: metadata.stdlib.clone(),
        source_commit: options.source_commit.clone(),
        provenance: provenance(options),
        components,
        std_modules: Vec::new(),
    };
    add_bytes(
        &mut entries,
        root,
        "release.json",
        serde_json::to_vec_pretty(&manifest)
            .map_err(|error| ReleaseError::new(format!("serialize release.json: {error}")))?,
        0o644,
    );
    Ok(entries)
}

fn target_kit_entries(
    options: &PackageOptions,
    metadata: &CompilerMetadata,
    root: &str,
    payloads: &ArchivePayloads<'_>,
) -> Result<Vec<ArchiveEntry>, ReleaseError> {
    let mut entries = Vec::new();
    add_directory(&mut entries, root, "lib");
    add_directory(&mut entries, root, "docs");
    add_directory(&mut entries, root, "LICENSES");
    add_bytes(
        &mut entries,
        root,
        "lib/libscatto_runtime.a",
        payloads.runtime.to_vec(),
        0o644,
    );
    if let Some(adapter) = payloads.net_adapter {
        add_bytes(
            &mut entries,
            root,
            &format!("lib/{}", scatto_abi::NET_ADAPTER_ARCHIVE_BASENAME),
            adapter.to_vec(),
            0o644,
        );
    }
    if let Some(adapter) = payloads.http_server_adapter {
        add_bytes(
            &mut entries,
            root,
            &format!(
                "lib/{}",
                scatto_abi::http_server::HTTP_SERVER_ADAPTER_ARCHIVE_BASENAME
            ),
            adapter.to_vec(),
            0o644,
        );
    }
    if let Some(adapter) = payloads.sqlite_adapter {
        add_bytes(
            &mut entries,
            root,
            &format!(
                "lib/{}",
                scatto_abi::sqlite::SQLITE_ADAPTER_ARCHIVE_BASENAME
            ),
            adapter.to_vec(),
            0o644,
        );
    }
    add_compression_archive(&mut entries, root, "lib", payloads.compress_adapter);
    if let Some(outbox) = payloads.outbox {
        outbox.add_entries(&mut entries, root);
    }
    add_source_file(
        &mut entries,
        options,
        root,
        "docs/RUNTIME-ABI.md",
        "docs/04-runtime-abi.md",
        0o644,
    )?;
    add_source_file(
        &mut entries,
        options,
        root,
        "LICENSES/MIT.txt",
        "LICENSE-MIT",
        0o644,
    )?;
    add_source_file(
        &mut entries,
        options,
        root,
        "LICENSES/Apache-2.0.txt",
        "LICENSE-APACHE",
        0o644,
    )?;
    add_notice_entries(&mut entries, root, payloads.notices);
    let readme = target_readme(metadata, root, payloads.outbox.is_some());
    add_bytes(&mut entries, root, "README.md", readme.into_bytes(), 0o644);
    add_bytes(
        &mut entries,
        root,
        sbom::SBOM_FILE_NAME,
        payloads.sbom.to_vec(),
        0o644,
    );
    let components = component_records(root, &entries, "release-target.json")?;
    let manifest = TargetKitManifest {
        schema: RELEASE_SCHEMA_VERSION,
        kind: "target-kit".to_owned(),
        target: metadata.target.clone(),
        abi: metadata.abi.clone(),
        source_commit: options.source_commit.clone(),
        provenance: provenance(options),
        requirements: target_requirements(),
        components,
        std_modules: Vec::new(),
    };
    add_bytes(
        &mut entries,
        root,
        "release-target.json",
        serde_json::to_vec_pretty(&manifest).map_err(|error| {
            ReleaseError::new(format!("serialize release-target.json: {error}"))
        })?,
        0o644,
    );
    Ok(entries)
}

fn add_compression_archive(
    entries: &mut Vec<ArchiveEntry>,
    root: &str,
    directory: &str,
    bytes: Option<&[u8]>,
) {
    if let Some(bytes) = bytes {
        add_bytes(
            entries,
            root,
            &format!(
                "{directory}/{}",
                scatto_abi::compress::COMPRESS_ADAPTER_ARCHIVE_BASENAME
            ),
            bytes.to_vec(),
            0o644,
        );
    }
}

fn provenance(options: &PackageOptions) -> Provenance {
    Provenance {
        source_commit: options.source_commit.clone(),
        producer: format!("scatto-release {}", env!("CARGO_PKG_VERSION")),
        signed: false,
    }
}

fn target_requirements() -> TargetRequirements {
    match host_target() {
        "x86_64-unknown-linux-gnu" => TargetRequirements {
            linker: "cc".to_owned(),
            platform: "Ubuntu 24.04 x86_64 / glibc".to_owned(),
            system_libraries: ["gcc_s", "util", "rt", "pthread", "m", "dl", "c"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            notes: vec![
                "Rust and Cargo are not required to use this target kit.".to_owned(),
                "A glibc development environment and the platform C linker are required."
                    .to_owned(),
            ],
        },
        "aarch64-apple-darwin" => TargetRequirements {
            linker: "cc".to_owned(),
            platform: "macOS arm64".to_owned(),
            system_libraries: Vec::new(),
            notes: vec![
                "Rust and Cargo are not required to use this target kit.".to_owned(),
                "The system Apple Clang toolchain and signed macOS runtime are required."
                    .to_owned(),
            ],
        },
        _ => TargetRequirements {
            linker: "cc".to_owned(),
            platform: "unsupported".to_owned(),
            system_libraries: Vec::new(),
            notes: vec!["Unsupported packaging host.".to_owned()],
        },
    }
}

fn release_readme(metadata: &CompilerMetadata, root: &str, with_outbox: bool) -> String {
    format!(
        "# Scatto {version} for {target}\n\n\
         This internal toolchain archive contains `bin/scatto`, the matching\n\
         `bin/libscatto_runtime.a` sidecar and any selected optional adapter\n\
         archives. It does not require Rust or Cargo.\n\n\
         ```sh\n\
         tar -xzf {root}.tar.gz\n\
         ./{root}/bin/scatto --version --json\n\
         ./{root}/bin/scatto new hello\n\
         cd hello\n\
         ../{root}/bin/scatto run\n\
         ```\n\n\
         A system C linker is still used for native executables. Runtime ABI:\n\
         `{abi}`. This archive has SHA-256 provenance and is not a signed public\n\
         release.\n{outbox}",
        outbox = outbox_installation(with_outbox),
        version = metadata.compiler,
        target = metadata.target,
        abi = metadata.abi,
        root = root,
    )
}

fn target_readme(metadata: &CompilerMetadata, root: &str, with_outbox: bool) -> String {
    format!(
        "# Scatto target kit for {target}\n\n\
         This archive contains `lib/libscatto_runtime.a`, runtime ABI `{abi}`,\n\
         any selected optional adapters, and the target requirements in\n\
         `release-target.json`. It is intended\n\
         for matching Scatto toolchains only. No cross-compilation is implied.\n\
         No external standard-library modules are packaged: current `std`\n\
         builtins are compiler/runtime intrinsics.\n\n\
         Root directory: `{root}`.\n{outbox}",
        outbox = outbox_installation(with_outbox),
        target = metadata.target,
        abi = metadata.abi,
        root = root,
    )
}

fn outbox_installation(with_outbox: bool) -> &'static str {
    if with_outbox {
        "\nThe bundled `registry/` is an offline registry. Set `SCATTO_REGISTRY` to\n\
         its absolute path, then run `scatto add scatto-labs/scatto-outbox@0.1.0`\n\
         and `scatto fetch` from your project. The outbox uses the bundled\n\
         SQLite adapter and explicit filesystem grants.\n"
    } else {
        ""
    }
}

fn add_source_file(
    entries: &mut Vec<ArchiveEntry>,
    options: &PackageOptions,
    root: &str,
    archive_path: &str,
    source_path: &str,
    mode: u32,
) -> Result<(), ReleaseError> {
    let source = options.source_root.join(source_path);
    require_regular_file(&source, source_path)?;
    add_bytes(entries, root, archive_path, read_component(&source)?, mode);
    Ok(())
}

fn add_tree(
    entries: &mut Vec<ArchiveEntry>,
    options: &PackageOptions,
    root: &str,
    archive_prefix: &str,
    source_prefix: &Path,
) -> Result<(), ReleaseError> {
    let source_root = options.source_root.join(source_prefix);
    let mut paths = BTreeSet::new();
    collect_tree(&source_root, &source_root, &mut paths, 0)?;
    for relative in paths {
        if relative.file_name().and_then(|name| name.to_str()) == Some(".DS_Store") {
            continue;
        }
        let archive_path = format!(
            "{archive_prefix}/{}",
            relative
                .to_str()
                .ok_or_else(|| ReleaseError::new("schema path is not UTF-8"))?
                .replace(std::path::MAIN_SEPARATOR, "/")
        );
        add_source_file(
            entries,
            options,
            root,
            &archive_path,
            source_prefix
                .join(&relative)
                .to_str()
                .ok_or_else(|| ReleaseError::new("schema source path is not UTF-8"))?,
            0o644,
        )?;
    }
    Ok(())
}

fn collect_tree(
    root: &Path,
    base: &Path,
    paths: &mut BTreeSet<PathBuf>,
    depth: usize,
) -> Result<(), ReleaseError> {
    if depth >= 4 {
        return Err(ReleaseError::new(format!(
            "packaging tree exceeds four levels: {}",
            root.display()
        )));
    }
    let mut entries = fs::read_dir(root)
        .map_err(|error| ReleaseError::io("read directory", root, error))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| ReleaseError::io("read directory entry", root, error))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path)
            .map_err(|error| ReleaseError::io("inspect tree entry", &path, error))?;
        if metadata.file_type().is_symlink() {
            return Err(ReleaseError::new(format!(
                "symlinks are not allowed in packaged trees: {}",
                path.display()
            )));
        }
        if metadata.is_dir() {
            collect_tree(&path, base, paths, depth + 1)?;
        } else if metadata.is_file() {
            let relative = path.strip_prefix(base).map_err(|_| {
                ReleaseError::new(format!("tree entry escaped its root: {}", path.display()))
            })?;
            paths.insert(relative.to_path_buf());
        } else {
            return Err(ReleaseError::new(format!(
                "unsupported packaged tree entry: {}",
                path.display()
            )));
        }
    }
    Ok(())
}

fn add_directory(entries: &mut Vec<ArchiveEntry>, root: &str, relative: &str) {
    entries.push(ArchiveEntry {
        name: format!("{root}/{relative}/"),
        data: Vec::new(),
        mode: 0o755,
        directory: true,
    });
}

fn add_notice_entries(
    entries: &mut Vec<ArchiveEntry>,
    root: &str,
    notices: &notices::GeneratedNotices,
) {
    add_bytes(
        entries,
        root,
        notices::NOTICES_FILE_NAME,
        notices.bytes.clone(),
        0o644,
    );
    if !notices.license_texts.is_empty() {
        add_directory(entries, root, notices::LICENSE_DIR);
        for text in &notices.license_texts {
            add_bytes(entries, root, &text.path, text.bytes.clone(), 0o644);
        }
    }
    if !notices.notice_files.is_empty() {
        add_directory(entries, root, notices::NOTICE_DIR);
        for file in &notices.notice_files {
            add_bytes(entries, root, &file.path, file.bytes.clone(), 0o644);
        }
    }
}

fn add_bytes(
    entries: &mut Vec<ArchiveEntry>,
    root: &str,
    relative: &str,
    data: Vec<u8>,
    mode: u32,
) {
    entries.push(ArchiveEntry {
        name: format!("{root}/{relative}"),
        data,
        mode,
        directory: false,
    });
}

fn component_records(
    root: &str,
    entries: &[ArchiveEntry],
    excluded: &str,
) -> Result<Vec<ComponentRecord>, ReleaseError> {
    let excluded = format!("{root}/{excluded}");
    let mut components = entries
        .iter()
        .filter(|entry| !entry.directory && entry.name != excluded)
        .map(|entry| {
            let relative = entry
                .name
                .strip_prefix(root)
                .and_then(|path| path.strip_prefix('/'))
                .ok_or_else(|| ReleaseError::new("archive component has an invalid root"))?;
            Ok(ComponentRecord {
                path: relative.to_owned(),
                sha256: sha256(&entry.data),
                bytes: entry.data.len() as u64,
            })
        })
        .collect::<Result<Vec<_>, ReleaseError>>()?;
    components.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(components)
}

fn read_component(path: &Path) -> Result<Vec<u8>, ReleaseError> {
    let length = file_length(path)?;
    if length > MAX_COMPONENT_BYTES {
        return Err(ReleaseError::new(format!(
            "component exceeds {} bytes: {}",
            MAX_COMPONENT_BYTES,
            path.display()
        )));
    }
    fs::read(path).map_err(|error| ReleaseError::io("read component", path, error))
}

fn file_length(path: &Path) -> Result<u64, ReleaseError> {
    fs::metadata(path)
        .map(|metadata| metadata.len())
        .map_err(|error| ReleaseError::io("inspect file", path, error))
}

fn write_archive(path: &Path, entries: &[ArchiveEntry]) -> Result<(), ReleaseError> {
    let file =
        fs::File::create(path).map_err(|error| ReleaseError::io("create archive", path, error))?;
    write_archive_to(file, entries)?
        .flush()
        .map_err(|error| ReleaseError::io("flush release archive", path, error))
}

fn write_archive_to<W: Write>(writer: W, entries: &[ArchiveEntry]) -> Result<W, ReleaseError> {
    let encoder = GzBuilder::new()
        .mtime(0)
        .write(writer, Compression::default());
    let mut builder = tar::Builder::new(encoder);
    builder.mode(tar::HeaderMode::Deterministic);
    let mut sorted: Vec<_> = entries.iter().collect();
    sorted.sort_by(|left, right| left.name.cmp(&right.name));
    for entry in sorted {
        let mut header = tar::Header::new_gnu();
        header.set_uid(0);
        header.set_gid(0);
        header.set_mtime(0);
        header.set_mode(entry.mode);
        if entry.directory {
            header.set_entry_type(tar::EntryType::Directory);
            header.set_size(0);
            header
                .set_path(&entry.name)
                .map_err(|error| ReleaseError::new(format!("set tar path: {error}")))?;
            header.set_cksum();
            builder.append(&header, io::empty()).map_err(|error| {
                ReleaseError::io("append tar directory", Path::new(&entry.name), error)
            })?;
        } else {
            header.set_entry_type(tar::EntryType::Regular);
            header.set_size(entry.data.len() as u64);
            header
                .set_path(&entry.name)
                .map_err(|error| ReleaseError::new(format!("set tar path: {error}")))?;
            header.set_cksum();
            builder
                .append(&header, Cursor::new(&entry.data))
                .map_err(|error| {
                    ReleaseError::io("append tar file", Path::new(&entry.name), error)
                })?;
        }
    }
    let encoder = builder
        .into_inner()
        .map_err(|error| ReleaseError::new(format!("finish tar archive: {error}")))?;
    encoder
        .finish()
        .map_err(|error| ReleaseError::new(format!("finish gzip archive: {error}")))
}

fn extract_archive(archive: &Path, destination: &Path) -> Result<PathBuf, ReleaseError> {
    let file = fs::File::open(archive)
        .map_err(|error| ReleaseError::io("open archive", archive, error))?;
    let decoder = GzDecoder::new(file);
    let mut tar = tar::Archive::new(decoder);
    let mut entries = 0usize;
    let mut bytes = 0u64;
    let mut top_levels = BTreeSet::new();
    for entry in tar
        .entries()
        .map_err(|error| ReleaseError::io("read archive entries", archive, error))?
    {
        let mut entry =
            entry.map_err(|error| ReleaseError::io("read archive entry", archive, error))?;
        entries += 1;
        if entries > MAX_ARCHIVE_ENTRIES {
            return Err(ReleaseError::new("release archive has too many entries"));
        }
        let path = entry
            .path()
            .map_err(|error| ReleaseError::new(format!("invalid archive path: {error}")))?
            .into_owned();
        validate_archive_path(&path)?;
        if let Some(Component::Normal(first)) = path.components().next() {
            top_levels.insert(first.to_owned());
        }
        let kind = entry.header().entry_type();
        if !kind.is_file() && !kind.is_dir() {
            return Err(ReleaseError::new(format!(
                "release archive contains unsupported entry type for {}",
                path.display()
            )));
        }
        let entry_size = entry
            .header()
            .size()
            .map_err(|error| ReleaseError::new(format!("invalid archive entry size: {error}")))?;
        bytes = bytes
            .checked_add(entry_size)
            .ok_or_else(|| ReleaseError::new("release archive size overflow"))?;
        if bytes > MAX_EXTRACTED_BYTES {
            return Err(ReleaseError::new("release archive expands beyond 512 MiB"));
        }
        entry
            .unpack_in(destination)
            .map_err(|error| ReleaseError::io("extract archive entry", &path, error))?;
    }
    if top_levels.len() != 1 {
        return Err(ReleaseError::new(format!(
            "release archive must contain exactly one top-level directory, found {}",
            top_levels.len()
        )));
    }
    let root = destination.join(
        top_levels
            .into_iter()
            .next()
            .ok_or_else(|| ReleaseError::new("release archive has no root"))?,
    );
    if !root.is_dir() {
        return Err(ReleaseError::new("release archive root is not a directory"));
    }
    Ok(root)
}

fn validate_archive_path(path: &Path) -> Result<(), ReleaseError> {
    if path.is_absolute() || path.as_os_str().is_empty() {
        return Err(ReleaseError::new("archive path must be relative"));
    }
    if path
        .components()
        .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(ReleaseError::new(format!(
            "archive path contains a non-normal component: {}",
            path.display()
        )));
    }
    Ok(())
}

fn write_sha256_sidecar(output: &Path, archive_name: &str, hash: &str) -> Result<(), ReleaseError> {
    write_atomic(
        &output.join(format!("{archive_name}.sha256")),
        format!("{hash}  {archive_name}\n").into_bytes(),
    )
}

fn write_atomic(path: &Path, data: Vec<u8>) -> Result<(), ReleaseError> {
    let parent = path
        .parent()
        .ok_or_else(|| ReleaseError::new(format!("path has no parent: {}", path.display())))?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| ReleaseError::new(format!("path has no UTF-8 name: {}", path.display())))?;
    let temporary = parent.join(format!(".{file_name}.{}.tmp", std::process::id()));
    let result = (|| {
        fs::write(&temporary, data)
            .map_err(|error| ReleaseError::io("write temporary file", &temporary, error))?;
        fs::rename(&temporary, path).map_err(|error| ReleaseError::io("publish file", path, error))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn create_directory(path: &Path) -> Result<(), ReleaseError> {
    fs::create_dir_all(path).map_err(|error| ReleaseError::io("create directory", path, error))
}

fn sha256_file(path: &Path) -> Result<String, ReleaseError> {
    fs::read(path)
        .map(|bytes| sha256(&bytes))
        .map_err(|error| ReleaseError::io("hash file", path, error))
}

fn sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut output = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(output, "{byte:02x}");
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(1);

    fn temporary_directory(label: &str) -> PathBuf {
        let id = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
        let directory = env::temp_dir().join(format!(
            "scatto-release-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).expect("temporary directory");
        directory
    }

    fn test_source_root(directory: &Path) -> PathBuf {
        let root = directory.join("source");
        fs::create_dir_all(root.join("docs")).expect("docs");
        fs::create_dir_all(root.join("schemas/extensions")).expect("schemas");
        fs::write(root.join("docs/26-getting-started.md"), "getting started\n")
            .expect("getting started");
        fs::write(root.join("docs/04-runtime-abi.md"), "runtime ABI\n").expect("runtime ABI");
        fs::write(
            root.join("docs/22-native-adapter-inventory.md"),
            "adapter inventory\n",
        )
        .expect("inventory");
        fs::write(root.join("schemas/README.md"), "schemas\n").expect("schema readme");
        fs::write(root.join("schemas/diagnostics.schema.json"), "{}\n").expect("schema");
        fs::write(
            root.join("schemas/extensions/audit-report.schema.json"),
            "{}\n",
        )
        .expect("extension schema");
        fs::write(root.join("LICENSE-MIT"), "MIT\n").expect("MIT");
        fs::write(root.join("LICENSE-APACHE"), "Apache\n").expect("Apache");
        fs::write(root.join("THIRD_PARTY_NOTICES.md"), "notices\n").expect("notices");
        let vendored_source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../scatto-net/data");
        let vendored_destination = root.join("crates/scatto-net/data");
        fs::create_dir_all(&vendored_destination).expect("vendored PSL fixture");
        for name in ["public_suffix_list.dat", "README.md", "MPL-2.0.txt"] {
            fs::copy(vendored_source.join(name), vendored_destination.join(name))
                .unwrap_or_else(|error| panic!("copy vendored PSL fixture {name}: {error}"));
        }
        fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nmembers = [\"scatto-cli\", \"scatto-runtime\", \"scatto-net-adapter\", \"scatto-http-server-adapter\"]\nresolver = \"2\"\n",
        )
        .expect("fixture workspace");
        for (name, license) in [
            ("scatto-cli", Some("MIT OR Apache-2.0")),
            ("scatto-runtime", None),
            ("scatto-net-adapter", Some("MIT/Apache-2.0")),
            ("scatto-http-server-adapter", Some("Apache-2.0")),
        ] {
            let member = root.join(name);
            fs::create_dir_all(member.join("src")).expect("fixture member");
            let license = license
                .map(|license| format!("license = \"{license}\"\n"))
                .unwrap_or_default();
            fs::write(
                member.join("Cargo.toml"),
                format!(
                    "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n{license}"
                ),
            )
            .expect("fixture manifest");
            fs::write(member.join("src/lib.rs"), "").expect("fixture source");
        }
        let status = Command::new(env!("CARGO"))
            .args(["generate-lockfile", "--offline"])
            .current_dir(&root)
            .status()
            .expect("run cargo generate-lockfile");
        assert!(status.success(), "fixture lockfile generation");
        let sqlite = root.join("crates/scatto-sqlite-adapter");
        let sqlite_dep = root.join("crates/sqlite-fixture-dep");
        fs::create_dir_all(sqlite.join("src")).expect("SQLite fixture crate");
        fs::create_dir_all(sqlite_dep.join("src")).expect("SQLite fixture dependency");
        fs::write(
            sqlite.join("Cargo.toml"),
            "[package]\nname = \"scatto-sqlite-adapter\"\nversion = \"0.1.0\"\nedition = \"2021\"\nlicense = \"MIT OR Apache-2.0\"\n\n[workspace]\n\n[dependencies]\nsqlite-fixture-dep = { path = \"../sqlite-fixture-dep\" }\n",
        ).expect("SQLite fixture manifest");
        fs::write(sqlite.join("src/lib.rs"), "pub fn fixture() {}\n")
            .expect("SQLite fixture source");
        fs::write(
            sqlite_dep.join("Cargo.toml"),
            "[package]\nname = \"sqlite-fixture-dep\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n",
        ).expect("SQLite dependency manifest");
        fs::write(sqlite_dep.join("src/lib.rs"), "pub fn fixture() {}\n")
            .expect("SQLite dependency source");
        let status = Command::new(env!("CARGO"))
            .args(["generate-lockfile", "--offline"])
            .current_dir(&sqlite)
            .status()
            .expect("run SQLite fixture cargo generate-lockfile");
        assert!(status.success(), "SQLite fixture lockfile generation");
        root
    }

    fn static_archive_for_target(target: &str, abi_marker: bool) -> Vec<u8> {
        let mut object = if target == "aarch64-apple-darwin" {
            let mut object = vec![0u8; 16];
            object[..8].copy_from_slice(&[0xcf, 0xfa, 0xed, 0xfe, 0x0c, 0, 0, 1]);
            object
        } else {
            let mut object = vec![0u8; 20];
            object[..6].copy_from_slice(&[0x7f, b'E', b'L', b'F', 2, 1]);
            object[18..20].copy_from_slice(&[62, 0]);
            object
        };
        if abi_marker {
            object.extend_from_slice(scatto_abi::sqlite::SQLITE_ADAPTER_ABI_SYMBOL.as_bytes());
        }
        let mut archive = b"!<arch>\n".to_vec();
        // macOS `ar` writes its symbol table with a BSD extended member name
        // (`#1/<length>`). Keep that member in the fixture so validation
        // exercises the native archive layout used by real Apple toolchains.
        let bsd_index_name = b"__.SYMDEF";
        let mut bsd_index = bsd_index_name.to_vec();
        bsd_index.extend_from_slice(&[0; 8]);
        let index_header = format!(
            "{:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
            format!("#1/{}", bsd_index_name.len()),
            "0",
            "0",
            "0",
            "100644",
            bsd_index.len()
        );
        assert_eq!(index_header.len(), 60);
        archive.extend_from_slice(index_header.as_bytes());
        archive.extend_from_slice(&bsd_index);
        if bsd_index.len() & 1 == 1 {
            archive.push(b'\n');
        }
        let header = format!(
            "{:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
            "adapter.o/",
            "0",
            "0",
            "0",
            "100644",
            object.len()
        );
        assert_eq!(header.len(), 60);
        archive.extend_from_slice(header.as_bytes());
        archive.extend_from_slice(&object);
        if object.len() & 1 == 1 {
            archive.push(b'\n');
        }
        archive
    }

    fn write_sqlite_adapter(directory: &Path, target: &str, abi_marker: bool) -> PathBuf {
        let archive_path = directory.join(scatto_abi::sqlite::SQLITE_ADAPTER_ARCHIVE_BASENAME);
        let bytes = static_archive_for_target(target, abi_marker);
        fs::write(&archive_path, &bytes).expect("write SQLite adapter archive");
        let metadata = serde_json::json!({
            "schema": 1,
            "target": target,
            "sqlite_abi": scatto_abi::sqlite::SQLITE_ADAPTER_ABI_VERSION,
            "archive_sha256": sha256(&bytes),
        });
        fs::write(
            format!("{}.metadata.json", archive_path.display()),
            serde_json::to_vec(&metadata).expect("serialize SQLite adapter metadata"),
        )
        .expect("write SQLite adapter metadata");
        archive_path
    }

    #[test]
    fn source_commit_and_archive_paths_are_strict() {
        assert!(validate_source_commit(&"a".repeat(40)).is_ok());
        assert!(validate_source_commit("abc").is_err());
        assert!(validate_source_commit(&"A".repeat(40)).is_err());
        assert!(validate_archive_path(Path::new("root/bin/scatto")).is_ok());
        assert!(validate_archive_path(Path::new("../scatto")).is_err());
        assert!(validate_archive_path(Path::new("/scatto")).is_err());
    }

    #[test]
    fn optional_sqlite_adapter_requires_the_pinned_archive_name() {
        let directory = temporary_directory("sqlite-path");
        let wrong_name = directory.join("sqlite.a");
        fs::write(&wrong_name, b"archive").expect("fixture adapter");
        assert!(
            read_optional_adapter(
                Some(&wrong_name),
                scatto_abi::sqlite::SQLITE_ADAPTER_ARCHIVE_BASENAME,
                "SQLite adapter archive",
            )
            .is_err()
        );
        assert!(
            read_optional_adapter(
                None,
                scatto_abi::sqlite::SQLITE_ADAPTER_ARCHIVE_BASENAME,
                "SQLite adapter archive",
            )
            .expect("adapter omitted")
            .is_none()
        );
        let archive_path = write_sqlite_adapter(&directory, host_target(), true);
        let archive = fs::read(&archive_path).expect("adapter bytes");
        validate_sqlite_adapter_archive(&archive_path, &archive, host_target())
            .expect("valid target archive");
        assert!(
            validate_sqlite_adapter_archive(&archive_path, b"not an archive", host_target())
                .is_err()
        );
        assert!(
            validate_sqlite_adapter_archive(
                &archive_path,
                &static_archive_for_target(host_target(), false),
                host_target()
            )
            .unwrap_err()
            .to_string()
            .contains("ABI marker")
        );
        let other_target = if host_target() == "aarch64-apple-darwin" {
            "x86_64-unknown-linux-gnu"
        } else {
            "aarch64-apple-darwin"
        };
        assert!(
            validate_sqlite_adapter_archive(
                &archive_path,
                &static_archive_for_target(other_target, true),
                host_target()
            )
            .is_err()
        );
        fs::remove_dir_all(directory).expect("cleanup");
    }

    #[test]
    fn archive_bytes_are_deterministic() {
        let directory = temporary_directory("deterministic");
        let entries = vec![
            ArchiveEntry {
                name: "scatto/".to_owned(),
                data: Vec::new(),
                mode: 0o755,
                directory: true,
            },
            ArchiveEntry {
                name: "scatto/bin/scatto".to_owned(),
                data: b"binary\n".to_vec(),
                mode: 0o755,
                directory: false,
            },
        ];
        let first = directory.join("first.tar.gz");
        let second = directory.join("second.tar.gz");
        write_archive(&first, &entries).expect("first archive");
        write_archive(&second, &entries).expect("second archive");
        assert_eq!(
            fs::read(&first).expect("first bytes"),
            fs::read(&second).expect("second bytes")
        );
        fs::remove_dir_all(directory).expect("cleanup");
    }

    #[test]
    fn package_builds_expected_archives_and_manifest() {
        let directory = temporary_directory("package");
        let source_root = test_source_root(&directory);
        let compiler = directory.join("scatto");
        let metadata = format!(
            "{{\"schema\":1,\"compiler\":\"0.1.0\",\"abi\":\"{}\",\"edition\":\"2026\",\"std\":\"0.1.0\",\"target\":\"{}\"}}\n",
            scatto_abi::ABI_VERSION,
            host_target()
        );
        fs::write(
            &compiler,
            format!(
                "#!/bin/sh\nprintf '%s' '{}'\n",
                metadata.replace('\'', "'\\''")
            ),
        )
        .expect("compiler script");
        fs::set_permissions(&compiler, fs::Permissions::from_mode(0o755))
            .expect("compiler executable");
        let runtime = directory.join("libscatto_runtime.a");
        fs::write(&runtime, b"runtime archive\n").expect("runtime");
        let net_adapter = directory.join(scatto_abi::NET_ADAPTER_ARCHIVE_BASENAME);
        fs::write(&net_adapter, b"net adapter archive\n").expect("net adapter");
        let http_server_adapter =
            directory.join(scatto_abi::http_server::HTTP_SERVER_ADAPTER_ARCHIVE_BASENAME);
        fs::write(&http_server_adapter, b"server adapter archive\n").expect("server adapter");
        let sqlite_adapter = write_sqlite_adapter(&directory, host_target(), true);
        let output = directory.join("dist");
        let sqlite_bytes = fs::read(&sqlite_adapter).expect("SQLite archive bytes");
        let metadata_path = PathBuf::from(format!("{}.metadata.json", sqlite_adapter.display()));
        let mut bad_metadata: serde_json::Value =
            serde_json::from_slice(&fs::read(&metadata_path).expect("adapter metadata"))
                .expect("parse adapter metadata");
        bad_metadata["archive_sha256"] = serde_json::Value::String("0".repeat(64));
        fs::write(
            &metadata_path,
            serde_json::to_vec(&bad_metadata).expect("serialize bad metadata"),
        )
        .expect("write bad metadata");
        let failed = package(&PackageOptions {
            formatter: None,
            compiler: compiler.clone(),
            runtime: runtime.clone(),
            net_adapter: Some(net_adapter.clone()),
            http_server_adapter: Some(http_server_adapter.clone()),
            sqlite_adapter: Some(sqlite_adapter.clone()),
            compress_adapter: None,
            with_outbox: false,
            source_root: source_root.clone(),
            output: output.clone(),
            source_commit: "a".repeat(40),
            sbom_created: Some("2026-11-29T00:00:00Z".to_owned()),
        });
        assert!(failed.unwrap_err().to_string().contains("checksum"));
        assert!(!output.exists(), "failed packaging must leave no output");
        let mut good_metadata: serde_json::Value = bad_metadata;
        good_metadata["archive_sha256"] = serde_json::Value::String(sha256(&sqlite_bytes));
        fs::write(
            &metadata_path,
            serde_json::to_vec(&good_metadata).expect("serialize corrected metadata"),
        )
        .expect("restore valid metadata");
        let formatter = directory.join("scatto-fmt");
        fs::write(&formatter, b"renderer payload").expect("formatter fixture");
        let outcome = package(&PackageOptions {
            formatter: Some(formatter),
            compiler: compiler.clone(),
            runtime: runtime.clone(),
            net_adapter: Some(net_adapter.clone()),
            http_server_adapter: Some(http_server_adapter.clone()),
            sqlite_adapter: Some(sqlite_adapter),
            compress_adapter: None,
            with_outbox: false,
            source_root: source_root.clone(),
            output: output.clone(),
            source_commit: "a".repeat(40),
            sbom_created: Some("2026-11-29T00:00:00Z".to_owned()),
        })
        .expect("package");
        assert_eq!(outcome.archives.len(), 2);
        assert_eq!(outcome.manifest, output.join("release-manifest.json"));
        assert!(outcome.manifest.is_file());
        assert_eq!(outcome.sbom.file, "SBOM.spdx.json");
        assert_eq!(outcome.sbom.format, "SPDX-2.3");
        assert_eq!(outcome.sbom.packages, 8);
        assert!(
            outcome
                .sbom
                .license_noassertion
                .iter()
                .any(|entry| entry.contains("scatto-runtime@0.1.0: <missing>")),
            "{:?}",
            outcome.sbom.license_noassertion
        );
        assert!(
            outcome
                .sbom
                .license_noassertion
                .iter()
                .any(|entry| entry.contains("scatto-net-adapter@0.1.0: MIT/Apache-2.0")),
            "{:?}",
            outcome.sbom.license_noassertion
        );
        assert!(
            outcome
                .sbom
                .license_noassertion
                .iter()
                .any(|entry| entry == "sqlite-fixture-dep@0.1.0: <missing>"),
            "missing SPDX metadata must remain explicit in the SBOM: {:?}",
            outcome.sbom.license_noassertion
        );
        assert!(
            outcome
                .archives
                .iter()
                .all(|archive| output.join(&archive.file).is_file())
        );
        assert!(output.join("release-manifest.json").is_file());
        let sbom_bytes = fs::read(output.join("SBOM.spdx.json")).expect("SBOM bytes");
        assert_eq!(sha256(&sbom_bytes), outcome.sbom.sha256);
        let sbom: serde_json::Value = serde_json::from_slice(&sbom_bytes).expect("SBOM JSON");
        assert_eq!(sbom["spdxVersion"], "SPDX-2.3");
        assert!(
            sbom["packages"]
                .as_array()
                .expect("SBOM packages")
                .iter()
                .all(|package| package["licenseConcluded"] == "NOASSERTION")
        );
        assert!(
            sbom["packages"]
                .as_array()
                .expect("SBOM packages")
                .iter()
                .any(|package| package["name"] == "scatto-sqlite-adapter")
        );
        assert!(
            sbom["packages"]
                .as_array()
                .expect("SBOM packages")
                .iter()
                .any(|package| package["name"] == "sqlite-fixture-dep")
        );
        assert_eq!(
            sbom["packages"]
                .as_array()
                .expect("SBOM packages")
                .iter()
                .find(|package| package["name"] == "sqlite-fixture-dep")
                .expect("SQLite fixture dependency")["licenseDeclared"],
            "NOASSERTION"
        );
        let sqlite_spdx_id = sbom["packages"]
            .as_array()
            .expect("SBOM packages")
            .iter()
            .find(|package| package["name"] == "scatto-sqlite-adapter")
            .expect("SQLite SBOM package")["SPDXID"]
            .as_str()
            .expect("SQLite SPDX identity");
        let fixture_dependency_spdx_id = sbom["packages"]
            .as_array()
            .expect("SBOM packages")
            .iter()
            .find(|package| package["name"] == "sqlite-fixture-dep")
            .expect("SQLite dependency SBOM package")["SPDXID"]
            .as_str()
            .expect("SQLite dependency SPDX identity");
        assert!(
            sbom["relationships"]
                .as_array()
                .expect("SBOM relationships")
                .iter()
                .any(
                    |relationship| relationship["spdxElementId"] == sqlite_spdx_id
                        && relationship["relationshipType"] == "DEPENDS_ON"
                        && relationship["relatedSpdxElement"] == fixture_dependency_spdx_id
                )
        );
        assert!(
            sbom["comment"]
                .as_str()
                .expect("SBOM comment")
                .contains("Public publication stays blocked")
        );
        assert_eq!(outcome.notices.file, "THIRD_PARTY_NOTICES.md");
        assert_eq!(outcome.notices.packages, 1);
        assert!(!outcome.notices.complete);
        assert_eq!(outcome.notices.unresolved.len(), 1);
        assert_eq!(outcome.notices.unresolved[0].reason, "missing-notice-file");
        let notices_bytes =
            fs::read(output.join("THIRD_PARTY_NOTICES.md")).expect("generated notices");
        assert_eq!(sha256(&notices_bytes), outcome.notices.sha256);
        let notices_text = String::from_utf8(notices_bytes).expect("notices text");
        assert!(notices_text.contains("Generated third-party license and notice inventory"));
        assert!(
            notices_text.contains("public-suffix-list@38e0f384d199f2c98b7417f699adfbe1df144e49")
        );
        assert!(notices_text.contains("missing-notice-file"));
        assert!(notices_text.contains("MPL-2.0"));
        assert!(
            output
                .join(format!("{}.sha256", outcome.archives[0].file))
                .is_file()
        );
        let manifest: serde_json::Value = serde_json::from_slice(
            &fs::read(output.join("release-manifest.json")).expect("manifest bytes"),
        )
        .expect("manifest JSON");
        assert_eq!(manifest["schema"], RELEASE_SCHEMA_VERSION);
        assert_eq!(manifest["source_commit"], "a".repeat(40));
        assert_eq!(manifest["archives"].as_array().expect("archives").len(), 2);
        assert_eq!(manifest["sbom"]["file"], "SBOM.spdx.json");
        assert_eq!(manifest["sbom"]["sha256"], outcome.sbom.sha256);
        assert_eq!(manifest["notices"]["file"], "THIRD_PARTY_NOTICES.md");
        assert_eq!(manifest["notices"]["complete"], false);
        assert_eq!(manifest["notices"]["packages"], 1);
        assert_eq!(manifest["notices"]["notice_files"], 0);
        assert_eq!(manifest["notices"]["license_texts"], 1);
        assert_eq!(manifest["notices"]["bundled_bytes"], 16_726);
        assert_eq!(
            manifest["sbom"]["license_noassertion"]
                .as_array()
                .expect("license_noassertion")
                .iter()
                .filter(|entry| entry.as_str() == Some("sqlite-fixture-dep@0.1.0: <missing>"))
                .count(),
            1
        );
        let extract_root = directory.join("extract");
        fs::create_dir_all(&extract_root).expect("create extraction root");
        let extracted = extract_archive(&output.join(&outcome.archives[0].file), &extract_root)
            .expect("extract toolchain");
        let packaged_formatter = extracted.join("bin/scatto-fmt");
        assert_eq!(fs::read(&packaged_formatter).unwrap(), b"renderer payload");
        assert_eq!(
            fs::metadata(&packaged_formatter)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o755
        );
        assert!(
            extracted
                .join("bin")
                .join(scatto_abi::NET_ADAPTER_ARCHIVE_BASENAME)
                .is_file()
        );
        assert!(
            extracted
                .join("bin")
                .join(scatto_abi::sqlite::SQLITE_ADAPTER_ARCHIVE_BASENAME)
                .is_file()
        );
        assert!(
            extracted
                .join("bin")
                .join(scatto_abi::http_server::HTTP_SERVER_ADAPTER_ARCHIVE_BASENAME)
                .is_file()
        );
        assert!(extracted.join("SBOM.spdx.json").is_file());
        assert!(extracted.join("THIRD_PARTY_NOTICES.md").is_file());
        let extracted_licenses = fs::read_dir(extracted.join("L"))
            .expect("bundled license directory")
            .map(|entry| entry.expect("license entry").path())
            .collect::<Vec<_>>();
        assert_eq!(extracted_licenses.len(), 1);
        assert!(
            fs::read(&extracted_licenses[0])
                .expect("extracted MPL license")
                .starts_with(b"Mozilla Public License Version 2.0\n")
        );
        let release = fs::read_to_string(extracted.join("release.json")).expect("release manifest");
        assert!(release.contains("SBOM.spdx.json"));
        assert!(release.contains("THIRD_PARTY_NOTICES.md"));
        assert!(release.contains(scatto_abi::NET_ADAPTER_ARCHIVE_BASENAME));
        assert!(release.contains(scatto_abi::http_server::HTTP_SERVER_ADAPTER_ARCHIVE_BASENAME));
        assert!(release.contains(scatto_abi::sqlite::SQLITE_ADAPTER_ARCHIVE_BASENAME));
        let release: serde_json::Value = serde_json::from_str(&release).expect("release JSON");
        let sqlite_component = release["components"]
            .as_array()
            .expect("components")
            .iter()
            .find(|component| {
                component["path"]
                    == format!(
                        "bin/{}",
                        scatto_abi::sqlite::SQLITE_ADAPTER_ARCHIVE_BASENAME
                    )
            })
            .expect("SQLite component record");
        assert_eq!(
            sqlite_component["sha256"],
            sha256(&static_archive_for_target(host_target(), true))
        );
        let extracted_sqlite = fs::read(
            extracted
                .join("bin")
                .join(scatto_abi::sqlite::SQLITE_ADAPTER_ARCHIVE_BASENAME),
        )
        .expect("extracted SQLite adapter");
        assert_eq!(
            extracted_sqlite,
            static_archive_for_target(host_target(), true)
        );
        let target_root = directory.join("extract-target");
        fs::create_dir_all(&target_root).expect("create target extraction root");
        let target_extracted =
            extract_archive(&output.join(&outcome.archives[1].file), &target_root)
                .expect("extract target kit");
        assert!(target_extracted.join("SBOM.spdx.json").is_file());
        assert!(target_extracted.join("THIRD_PARTY_NOTICES.md").is_file());
        assert_eq!(
            fs::read(
                target_extracted
                    .join("lib")
                    .join(scatto_abi::sqlite::SQLITE_ADAPTER_ARCHIVE_BASENAME)
            )
            .expect("target SQLite adapter"),
            static_archive_for_target(host_target(), true)
        );
        let target_release: serde_json::Value = serde_json::from_slice(
            &fs::read(target_extracted.join("release-target.json")).expect("target manifest bytes"),
        )
        .expect("target manifest JSON");
        let target_sqlite_component = target_release["components"]
            .as_array()
            .expect("target components")
            .iter()
            .find(|component| {
                component["path"]
                    == format!(
                        "lib/{}",
                        scatto_abi::sqlite::SQLITE_ADAPTER_ARCHIVE_BASENAME
                    )
            })
            .expect("target SQLite component record");
        assert_eq!(
            target_sqlite_component["sha256"],
            sha256(&static_archive_for_target(host_target(), true))
        );
        let extracted_target_licenses = fs::read_dir(target_extracted.join("L"))
            .expect("target kit license directory")
            .map(|entry| entry.expect("target license entry").path())
            .collect::<Vec<_>>();
        assert_eq!(extracted_target_licenses.len(), 1);
        assert!(
            fs::read(&extracted_target_licenses[0])
                .expect("target kit MPL license")
                .starts_with(b"Mozilla Public License Version 2.0\n")
        );

        let without_sqlite = directory.join("dist-without-sqlite");
        let no_sqlite_outcome = package(&PackageOptions {
            formatter: None,
            compiler,
            runtime,
            net_adapter: Some(net_adapter),
            http_server_adapter: Some(http_server_adapter),
            sqlite_adapter: None,
            compress_adapter: None,
            with_outbox: false,
            source_root,
            output: without_sqlite.clone(),
            source_commit: "a".repeat(40),
            sbom_created: Some("2026-11-29T00:00:00Z".to_owned()),
        })
        .expect("package without SQLite adapter");
        let no_sqlite_root = directory.join("extract-without-sqlite");
        fs::create_dir_all(&no_sqlite_root).expect("create no-SQLite extraction root");
        let no_sqlite_toolchain = extract_archive(
            &without_sqlite.join(&no_sqlite_outcome.archives[0].file),
            &no_sqlite_root,
        )
        .expect("extract no-SQLite toolchain");
        assert!(
            !no_sqlite_toolchain
                .join("bin")
                .join(scatto_abi::sqlite::SQLITE_ADAPTER_ARCHIVE_BASENAME)
                .exists()
        );
        assert_eq!(no_sqlite_outcome.sbom.packages, 6);
        fs::remove_dir_all(directory).expect("cleanup");
    }

    #[test]
    fn notice_entries_carry_generated_notices_and_texts() {
        let generated = notices::GeneratedNotices {
            bytes: b"# notices\n".to_vec(),
            packages: 1,
            resolved: 1,
            unresolved: Vec::new(),
            license_texts: vec![notices::BundledFile {
                path: "L/0123456789abcdef0123456789abcdef".to_owned(),
                bytes: b"MIT\n".to_vec(),
            }],
            notice_files: vec![notices::BundledFile {
                path: "N/0123456789abcdef0123456789abcdef".to_owned(),
                bytes: b"Notice\n".to_vec(),
            }],
            bundled_bytes: 11,
        };
        let mut entries = Vec::new();
        add_notice_entries(&mut entries, "root", &generated);
        let names = entries
            .iter()
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>();
        assert!(names.contains(&"root/THIRD_PARTY_NOTICES.md"));
        assert!(names.contains(&"root/L/"));
        assert!(names.contains(&"root/L/0123456789abcdef0123456789abcdef"));
        assert!(names.contains(&"root/N/"));
        assert!(names.contains(&"root/N/0123456789abcdef0123456789abcdef"));
    }

    #[test]
    fn notice_assets_fit_tar_paths_for_both_archive_roots() {
        let directory = temporary_directory("tar-paths");
        let digest = "a".repeat(64);
        let generated = notices::GeneratedNotices {
            bytes: b"# notices\n".to_vec(),
            packages: 1,
            resolved: 1,
            unresolved: Vec::new(),
            license_texts: vec![notices::BundledFile {
                path: format!("L/{}", &digest[..32]),
                bytes: b"MIT\n".to_vec(),
            }],
            notice_files: vec![notices::BundledFile {
                path: format!("N/{}", &digest[..32]),
                bytes: b"Notice\n".to_vec(),
            }],
            bundled_bytes: 10,
        };
        for root in [
            "scatto-0.1.0-aarch64-apple-darwin",
            "scatto-target-aarch64-apple-darwin-abi-0.20.0-0.1.0",
            "scatto-0.1.0-x86_64-unknown-linux-gnu",
            "scatto-target-x86_64-unknown-linux-gnu-abi-0.20.0-0.1.0",
        ] {
            let mut entries = Vec::new();
            add_notice_entries(&mut entries, root, &generated);
            let archive = directory.join(format!("{root}.tar.gz"));
            write_archive(&archive, &entries).expect("notice entries fit tar paths");
            let extract_root = directory.join(format!("extract-{root}"));
            fs::create_dir_all(&extract_root).expect("extract root");
            let extracted = extract_archive(&archive, &extract_root).expect("extract archive");
            assert!(extracted.join("THIRD_PARTY_NOTICES.md").is_file());
            assert!(extracted.join("L").join(&digest[..32]).is_file());
            assert!(extracted.join("N").join(&digest[..32]).is_file());
        }
        fs::remove_dir_all(directory).expect("cleanup");
    }
}
