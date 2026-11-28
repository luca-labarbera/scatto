use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use scatto_build::run_with_timeout;
use serde::Serialize;

/// Identity of the compiler under test, recorded so a report cannot be
/// attributed to the harness checkout instead of the binary that produced it.
#[derive(Debug, Clone, Serialize)]
pub struct CompilerProvenance {
    pub path: String,
    pub version_json: Option<String>,
    pub abi: Option<String>,
    pub bytes: Option<u64>,
    pub modified_unix: Option<i64>,
    /// Tree hash of `crates/scatto-runtime`, suffixed `-dirty` when the
    /// subtree has uncommitted changes. Runtime-only work moves this value
    /// while the compiler binary stays byte-identical.
    pub runtime_tree: Option<String>,
    pub abi_tree: Option<String>,
}

#[derive(Debug, Clone)]
pub struct HostInfo {
    pub os: String,
    pub arch: String,
    pub cpu: String,
    pub ram_bytes: u64,
    pub power_mode: String,
    pub runner_id: String,
}

#[derive(Debug)]
pub struct Measured {
    pub status_code: Option<i32>,
    pub timed_out: bool,
    pub elapsed: Duration,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub cpu_ms: Option<f64>,
    pub peak_rss_bytes: Option<u64>,
}

pub fn host_info(runner_id: &str) -> HostInfo {
    HostInfo {
        os: command_text("sw_vers", &["-productVersion"])
            .or_else(|| command_text("uname", &["-sr"]))
            .unwrap_or_else(|| format!("{} {}", std::env::consts::OS, std::env::consts::ARCH)),
        arch: command_text("uname", &["-m"]).unwrap_or_else(|| std::env::consts::ARCH.to_owned()),
        cpu: sysctl("machdep.cpu.brand_string")
            .or_else(|| sysctl("hw.model"))
            .unwrap_or_else(|| "unknown".to_owned()),
        ram_bytes: sysctl("hw.memsize")
            .and_then(|value| value.parse().ok())
            .unwrap_or(0),
        power_mode: power_mode(),
        runner_id: runner_id.to_owned(),
    }
}

pub fn timestamp() -> String {
    command_text("date", &["-u", "+%Y-%m-%dT%H:%M:%SZ"]).unwrap_or_else(|| {
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        format!(
            "1970-01-01T00:{:02}:{:02}Z",
            seconds / 60 % 60,
            seconds % 60
        )
    })
}

pub fn git_identity(root: &Path) -> String {
    let head = command_in(root, "git", &["rev-parse", "HEAD"]).unwrap_or_else(|| "unknown".into());
    let dirty = command_in(root, "git", &["status", "--porcelain"])
        .is_some_and(|status| !status.trim().is_empty());
    if dirty { format!("{head}-dirty") } else { head }
}

pub fn toolchains(root: &Path) -> BTreeMap<String, String> {
    let mut values = BTreeMap::new();
    values.insert(
        "rust".to_owned(),
        command_in(root, "rustc", &["--version"]).unwrap_or_else(|| "not_installed".to_owned()),
    );
    values.insert(
        "go".to_owned(),
        command_in(root, "go", &["version"]).unwrap_or_else(|| "not_installed".to_owned()),
    );
    values.insert(
        "cc".to_owned(),
        command_in(root, "cc", &["--version"])
            .unwrap_or_else(|| "not_installed".to_owned())
            .lines()
            .next()
            .unwrap_or("not_installed")
            .to_owned(),
    );
    values
}

pub fn compiler_provenance(root: &Path, scatto: &Path) -> CompilerProvenance {
    let path = if scatto.is_absolute() {
        scatto.to_path_buf()
    } else {
        root.join(scatto)
    };
    let version_json = Command::new(&path)
        .args(["--version", "--json"])
        .current_dir(root)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|text| text.trim().to_owned());
    let abi = version_json
        .as_deref()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
        .and_then(|value| {
            value
                .get("abi")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        });
    let metadata = fs::metadata(&path).ok();
    let bytes = metadata.as_ref().map(fs::Metadata::len);
    let modified_unix = metadata
        .and_then(|metadata| metadata.modified().ok())
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs() as i64);
    CompilerProvenance {
        path: path.display().to_string(),
        version_json,
        abi,
        bytes,
        modified_unix,
        runtime_tree: subtree_identity(root, "crates/scatto-runtime"),
        abi_tree: subtree_identity(root, "crates/scatto-abi"),
    }
}

fn subtree_identity(root: &Path, path: &str) -> Option<String> {
    let spec = format!("HEAD:{path}");
    let tree = command_in(root, "git", &["rev-parse", &spec])?;
    let tree = tree.trim().to_owned();
    let dirty = command_in(root, "git", &["status", "--porcelain", "--", path])
        .is_some_and(|status| !status.trim().is_empty());
    Some(if dirty { format!("{tree}-dirty") } else { tree })
}

pub fn run_measured(
    _root: &Path,
    program: impl AsRef<Path>,
    args: &[String],
    cwd: &Path,
    envs: &BTreeMap<OsString, OsString>,
    timeout: Duration,
    metrics_dir: &Path,
) -> Result<Measured, String> {
    fs::create_dir_all(metrics_dir).map_err(|error| error.to_string())?;
    let metrics_path = metrics_dir.join(format!(
        "time-{}-{}.txt",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let time = Path::new("/usr/bin/time");
    let use_time = time.is_file();
    let mut command = if use_time {
        let mut command = Command::new(time);
        #[cfg(target_os = "macos")]
        command.arg("-l");
        #[cfg(target_os = "linux")]
        command.arg("-v");
        command.arg("-o").arg(&metrics_path);
        command.arg(program.as_ref());
        command
    } else {
        Command::new(program.as_ref())
    };
    command.args(args).current_dir(cwd).env_clear();
    for (key, value) in envs {
        command.env(key, value);
    }
    let started = Instant::now();
    let outcome = run_with_timeout(command, timeout).map_err(|error| error.to_string())?;
    let fallback_elapsed = started.elapsed();
    let metrics = if use_time {
        fs::read_to_string(&metrics_path).ok()
    } else {
        None
    };
    let _ = fs::remove_file(&metrics_path);
    let (cpu_ms, peak_rss_bytes) = metrics
        .as_deref()
        .map(parse_time_metrics)
        .unwrap_or((None, None));
    Ok(Measured {
        status_code: outcome.status.code(),
        timed_out: outcome.timed_out,
        elapsed: if outcome.elapsed.is_zero() {
            fallback_elapsed
        } else {
            outcome.elapsed
        },
        stdout: outcome.stdout,
        stderr: outcome.stderr,
        cpu_ms,
        peak_rss_bytes,
    })
}

pub fn file_size(path: &Path) -> Option<u64> {
    fs::metadata(path).ok().map(|metadata| metadata.len())
}

pub fn directory_size(path: &Path) -> Option<u64> {
    let mut total = 0_u64;
    let mut pending = vec![path.to_path_buf()];
    while let Some(path) = pending.pop() {
        let metadata = fs::symlink_metadata(&path).ok()?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            pending.extend(
                fs::read_dir(&path)
                    .ok()?
                    .filter_map(|entry| entry.ok().map(|entry| entry.path())),
            );
        } else if metadata.is_file() {
            total = total.checked_add(metadata.len())?;
        }
    }
    Some(total)
}

fn parse_time_metrics(text: &str) -> (Option<f64>, Option<u64>) {
    #[cfg(target_os = "macos")]
    {
        parse_macos_metrics(text)
    }
    #[cfg(target_os = "linux")]
    {
        parse_linux_metrics(text)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = text;
        (None, None)
    }
}

#[cfg(target_os = "macos")]
fn parse_macos_metrics(text: &str) -> (Option<f64>, Option<u64>) {
    let mut cpu_seconds = None;
    let mut peak = None;
    for line in text.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        if fields.len() >= 6 && fields[1] == "real" {
            let user = fields[2].parse::<f64>().ok();
            let system = fields[4].parse::<f64>().ok();
            if let (Some(user), Some(system)) = (user, system) {
                cpu_seconds = Some(user + system);
            }
        }
        if line.contains("maximum resident set size") {
            peak = line
                .split_whitespace()
                .next()
                .and_then(|value| value.parse().ok());
        }
    }
    (cpu_seconds.map(|seconds| seconds * 1000.0), peak)
}

#[cfg(target_os = "linux")]
fn parse_linux_metrics(text: &str) -> (Option<f64>, Option<u64>) {
    let mut user = None;
    let mut system = None;
    let mut peak = None;
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("\tUser time (seconds): ") {
            user = value.trim().parse::<f64>().ok();
        } else if let Some(value) = line.strip_prefix("\tSystem time (seconds): ") {
            system = value.trim().parse::<f64>().ok();
        } else if let Some(value) = line.strip_prefix("\tMaximum resident set size (kbytes): ") {
            peak = value
                .trim()
                .parse::<u64>()
                .ok()
                .and_then(|value| value.checked_mul(1024));
        }
    }
    (
        user.zip(system)
            .map(|(user, system)| (user + system) * 1000.0),
        peak,
    )
}

fn power_mode() -> String {
    let output = command_text("pmset", &["-g", "batt"]).unwrap_or_default();
    if output.contains("AC Power") {
        "AC".to_owned()
    } else if output.contains("Battery Power") {
        "battery".to_owned()
    } else {
        "unknown".to_owned()
    }
}

fn sysctl(name: &str) -> Option<String> {
    command_text("sysctl", &["-n", name]).map(|value| value.trim().to_owned())
}

fn command_text(program: &str, args: &[&str]) -> Option<String> {
    command_in(Path::new("."), program, args)
}

fn command_in(root: &Path, program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program)
        .args(args)
        .current_dir(root)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

#[allow(dead_code)]
pub fn env_map(values: &[(&str, &OsStr)]) -> BTreeMap<OsString, OsString> {
    values
        .iter()
        .map(|(key, value)| (OsString::from(key), value.to_os_string()))
        .collect()
}
