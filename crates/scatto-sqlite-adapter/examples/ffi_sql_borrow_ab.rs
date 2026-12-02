//! Local microbenchmark for the synchronous C ABI SQL-copy removal.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use scatto_abi::sqlite::{SQLITE_OPEN_CREATE, SQLITE_STATUS_OK, SqliteHandle};

const QUERY: &str = "SELECT 42";
const WARMUP_ROUNDS: usize = 5;
const MEASURED_ROUNDS: usize = 60;
const CALLS_PER_ROUND: usize = 2_000;
const BOOTSTRAP_RESAMPLES: usize = 10_000;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cache_setting = std::env::var("SCATTO_SQLITE_HANDLE_CACHE").unwrap_or_default();
    if !matches!(
        cache_setting.trim().to_ascii_lowercase().as_str(),
        "0" | "off" | "false"
    ) {
        return Err("set SCATTO_SQLITE_HANDLE_CACHE=0 to disable the handle cache".into());
    }

    let database_path = unique_database_path();
    let path_bytes = database_path.to_string_lossy();
    let mut handle = SqliteHandle::default();
    // SAFETY: path_bytes remains alive and immutable for this synchronous call;
    // handle points to writable, correctly aligned output storage.
    let open_status = unsafe {
        scatto_sqlite_adapter::scatto_sqlite_adapter_open(
            path_bytes.as_ptr(),
            path_bytes.len(),
            SQLITE_OPEN_CREATE,
            0,
            &mut handle,
        )
    };
    check_status(open_status, "open")?;

    // Warm both modes so measured rounds share the same one-entry statement
    // cache state and the same SQLite connection.
    for _ in 0..WARMUP_ROUNDS {
        run_calls(handle, Mode::Borrow, CALLS_PER_ROUND)?;
        run_calls(handle, Mode::CopyBaseline, CALLS_PER_ROUND)?;
    }

    let mut rounds = Vec::with_capacity(MEASURED_ROUNDS);
    for round in 0..MEASURED_ROUNDS {
        let order = if round % 2 == 0 {
            [Mode::Borrow, Mode::CopyBaseline]
        } else {
            [Mode::CopyBaseline, Mode::Borrow]
        };
        let mut elapsed = [0_u128; 2];
        for mode in order {
            let started = Instant::now();
            run_calls(handle, mode, CALLS_PER_ROUND)?;
            elapsed[mode.index()] = started.elapsed().as_nanos();
        }
        rounds.push(elapsed);
    }

    // SAFETY: handle was returned by open and is closed exactly once here.
    let close_status = scatto_sqlite_adapter::scatto_sqlite_adapter_close(handle);
    check_status(close_status, "close")?;
    let _ = fs::remove_file(&database_path);

    let borrow_ns = rounds.iter().map(|round| round[0]).collect::<Vec<_>>();
    let copy_ns = rounds.iter().map(|round| round[1]).collect::<Vec<_>>();
    let ratios = rounds
        .iter()
        .map(|round| round[1] as f64 / round[0] as f64)
        .collect::<Vec<_>>();
    let (ci_low, ci_high) = bootstrap_median_interval(&ratios);
    let cpu = cpu_model();
    let os_version = os_version();
    let power = if cfg!(target_os = "macos") {
        command_version("pmset", "-g batt")
    } else {
        "not collected".to_owned()
    };
    let rustc = command_version("rustc", "--version");

    let result_path = std::env::args_os().nth(1).map(PathBuf::from);
    let json = format!(
        concat!(
            "{{\n",
            "  \"schema\": \"scatto.sqlite.ffi.sql-borrow-ab.v1\",\n",
            "  \"scope\": \"single-process adapter-local microbenchmark; not cross-language or full SQL workload\",\n",
            "  \"cache\": {{\"handle_cache\": \"off\", \"statement_cache\": \"one-entry query_int cache warmed before samples\"}},\n",
            "  \"workload\": {{\"sql\": \"{query}\", \"expected_scalar\": 42, \"database\": \"temporary file; constant SELECT, zero seeded rows\", \"calls_per_round\": {calls}, \"warmup_rounds_per_mode\": {warmups}, \"measured_paired_rounds\": {round_count}}},\n",
            "  \"host\": {{\"os\": \"{os}\", \"os_version\": \"{os_version}\", \"arch\": \"{arch}\", \"cpu\": \"{cpu}\", \"power_source_observation\": \"{power}\", \"rustc\": \"{rustc}\"}},\n",
            "  \"sqlite\": {{\"rusqlite\": \"0.43.0\", \"sqlite_version\": \"{sqlite_version}\", \"sqlite_version_number\": {sqlite_version_number}}},\n",
            "  \"method\": {{\"alternation\": \"borrow first on even rounds, copy-baseline first on odd rounds\", \"timer\": \"Instant around each 2000-call block\", \"paired_ratio\": \"copy-baseline elapsed / borrow elapsed\", \"bootstrap_resamples\": {bootstrap_count}, \"bootstrap_seed\": 3102}},\n",
            "  \"summary\": {{\"borrow_median_ns_per_round\": {borrow_median}, \"copy_baseline_median_ns_per_round\": {copy_median}, \"median_paired_copy_over_borrow_ratio\": {ratio_median:.6}, \"bootstrap_95_percent_interval\": [{ci_low:.6}, {ci_high:.6}]}},\n",
            "  \"raw_rounds_ns\": [\n{raw_rounds}\n  ]\n",
            "}}\n"
        ),
        query = QUERY,
        calls = CALLS_PER_ROUND,
        warmups = WARMUP_ROUNDS,
        round_count = MEASURED_ROUNDS,
        os = std::env::consts::OS,
        os_version = json_escape(&os_version),
        arch = std::env::consts::ARCH,
        cpu = json_escape(&cpu),
        power = json_escape(&power),
        rustc = json_escape(&rustc),
        sqlite_version = rusqlite::version(),
        sqlite_version_number = rusqlite::version_number(),
        bootstrap_count = BOOTSTRAP_RESAMPLES,
        borrow_median = median_u128(&borrow_ns),
        copy_median = median_u128(&copy_ns),
        ratio_median = median_f64(&ratios),
        ci_low = ci_low,
        ci_high = ci_high,
        raw_rounds = rounds
            .iter()
            .enumerate()
            .map(|(index, round)| {
                format!(
                    "    {{\"round\": {}, \"order\": \"{}\", \"borrow_ns\": {}, \"copy_baseline_ns\": {}}}",
                    index + 1,
                    if index % 2 == 0 { "borrow,copy" } else { "copy,borrow" },
                    round[0],
                    round[1]
                )
            })
            .collect::<Vec<_>>()
            .join(",\n"),
    );

    if let Some(path) = result_path {
        fs::write(path, &json)?;
    } else {
        print!("{json}");
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Mode {
    Borrow,
    CopyBaseline,
}

impl Mode {
    fn index(self) -> usize {
        match self {
            Self::Borrow => 0,
            Self::CopyBaseline => 1,
        }
    }
}

fn run_calls(
    handle: SqliteHandle,
    mode: Mode,
    count: usize,
) -> Result<(), Box<dyn std::error::Error>> {
    for _ in 0..count {
        let mut value = i64::MIN;
        let status = match mode {
            Mode::Borrow => {
                // SAFETY: QUERY has static storage and remains immutable through
                // the synchronous adapter call; value is writable output.
                unsafe {
                    scatto_sqlite_adapter::scatto_sqlite_adapter_query_int(
                        handle,
                        QUERY.as_ptr(),
                        QUERY.len(),
                        std::ptr::null(),
                        0,
                        &mut value,
                    )
                }
            }
            Mode::CopyBaseline => {
                // Reproduce the former adapter behavior: copy the byte slice,
                // decode UTF-8, and own another String before the same FFI call.
                let bytes = QUERY.as_bytes().to_vec();
                let sql = std::str::from_utf8(&bytes)?.to_owned();
                // SAFETY: sql remains alive and immutable through the
                // synchronous adapter call; value is writable output.
                unsafe {
                    scatto_sqlite_adapter::scatto_sqlite_adapter_query_int(
                        handle,
                        sql.as_ptr(),
                        sql.len(),
                        std::ptr::null(),
                        0,
                        &mut value,
                    )
                }
            }
        };
        check_status(status, "query_int")?;
        if value != 42 {
            return Err(format!("query_int returned {value}, expected 42").into());
        }
    }
    Ok(())
}

fn check_status(status: u32, operation: &str) -> Result<(), Box<dyn std::error::Error>> {
    if status == SQLITE_STATUS_OK {
        Ok(())
    } else {
        Err(format!("{operation} failed with SQLite adapter status {status}").into())
    }
}

fn unique_database_path() -> PathBuf {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after epoch")
        .as_nanos();
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target")
        .join(format!(
            "scatto-sql-borrow-ab-{}-{timestamp}.sqlite",
            std::process::id()
        ))
}

fn median_u128(values: &[u128]) -> u128 {
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let middle = sorted.len() / 2;
    if sorted.len().is_multiple_of(2) {
        (sorted[middle - 1] + sorted[middle]) / 2
    } else {
        sorted[middle]
    }
}

fn median_f64(values: &[f64]) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let middle = sorted.len() / 2;
    if sorted.len().is_multiple_of(2) {
        (sorted[middle - 1] + sorted[middle]) / 2.0
    } else {
        sorted[middle]
    }
}

fn bootstrap_median_interval(values: &[f64]) -> (f64, f64) {
    let mut state = 3_102_u64;
    let mut medians = Vec::with_capacity(BOOTSTRAP_RESAMPLES);
    for _ in 0..BOOTSTRAP_RESAMPLES {
        let mut sample = Vec::with_capacity(values.len());
        for _ in 0..values.len() {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            sample.push(values[(state as usize) % values.len()]);
        }
        medians.push(median_f64(&sample));
    }
    medians.sort_by(f64::total_cmp);
    let low = (BOOTSTRAP_RESAMPLES as f64 * 0.025).floor() as usize;
    let high = (BOOTSTRAP_RESAMPLES as f64 * 0.975).floor() as usize;
    (medians[low], medians[high.min(BOOTSTRAP_RESAMPLES - 1)])
}

fn cpu_model() -> String {
    if cfg!(target_os = "macos") {
        command_version("sysctl", "-n machdep.cpu.brand_string")
    } else {
        fs::read_to_string("/proc/cpuinfo")
            .ok()
            .and_then(|contents| {
                contents.lines().find_map(|line| {
                    line.strip_prefix("model name\t: ")
                        .or_else(|| line.strip_prefix("Hardware\t: "))
                        .map(str::to_owned)
                })
            })
            .unwrap_or_else(|| "unknown".to_owned())
    }
}

fn os_version() -> String {
    if cfg!(target_os = "macos") {
        command_version("sw_vers", "-productVersion")
    } else {
        fs::read_to_string("/etc/os-release")
            .ok()
            .and_then(|contents| {
                contents.lines().find_map(|line| {
                    line.strip_prefix("PRETTY_NAME=")
                        .map(|value| value.trim_matches('"').to_owned())
                })
            })
            .unwrap_or_else(|| "unknown".to_owned())
    }
}

fn command_version(command: &str, argument: &str) -> String {
    Command::new(command)
        .args(argument.split_whitespace())
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .filter(|output| !output.is_empty())
        .unwrap_or_else(|| "unknown".to_owned())
}

fn json_escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\t', "\\t")
        .replace('\r', "\\r")
}
