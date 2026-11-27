mod discovery;
mod doctor;
mod metadata;

use std::env;
use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;
use std::time::Duration;

use clap::{Arg, ArgAction, Command, error::ErrorKind};
use scatto_build::{
    BuildError, BuildOptions, BuildProfile, Project, ProjectError, RunPolicy, TestReport,
    create_project, resolve_runtime_archive,
};
use scatto_effects::Capability;

pub use metadata::{
    ABI_VERSION, COMPILER_VERSION, EDITION, SCHEMA_VERSION, STD_VERSION, TARGET, VersionInfo,
};

pub const EXIT_DIAGNOSTIC: u8 = 1;
pub const EXIT_USAGE: u8 = 2;
pub const EXIT_INTERNAL: u8 = 70;

const ARG_VERSION: &str = "version";
const ARG_JSON: &str = "json";
const ARG_RELEASE: &str = "release";
const ARG_CHECK: &str = "check";
const ARG_NAME: &str = "name";
const ARG_RESTRICTED: &str = "restricted";
const ARG_ALLOW: &str = "allow";
const ARG_PROGRAM_ARGS: &str = "args";
const ARG_VERBOSE: &str = "verbose";
const ARG_QUERY: &str = "query";
const ARG_LIMIT: &str = "limit";
const COMMAND_CHECK: &str = "check";
const COMMAND_BUILD: &str = "build";
const COMMAND_RUN: &str = "run";
const COMMAND_NEW: &str = "new";
const COMMAND_FMT: &str = "fmt";
const COMMAND_TEST: &str = "test";
const COMMAND_LSP: &str = "lsp";
const COMMAND_DOCTOR: &str = "doctor";
const COMMAND_CLI: &str = "cli";
const COMMAND_SEARCH: &str = "search";
const BENCH_TIMINGS_ENV: &str = "SCATTO_BENCH_TIMINGS_PATH";

pub fn command() -> Command {
    Command::new("scatto")
        .about("Strict code. Instant feedback.")
        .arg_required_else_help(true)
        .disable_version_flag(true)
        .arg(
            Arg::new(ARG_VERSION)
                .long("version")
                .action(ArgAction::SetTrue)
                .help("Print compiler version information"),
        )
        .arg(
            Arg::new(ARG_JSON)
                .long("json")
                .action(ArgAction::SetTrue)
                .requires(ARG_VERSION)
                .help("Use versioned machine-readable output"),
        )
        .subcommand(
            Command::new(COMMAND_CHECK)
                .about("Check the current Scatto project without generating code")
                .arg(
                    Arg::new(ARG_JSON)
                        .long("json")
                        .action(ArgAction::SetTrue)
                        .help("Write the schema-v1 diagnostic report to stdout"),
                ),
        )
        .subcommand(
            Command::new(COMMAND_BUILD)
                .about("Build dist/program without executing it")
                .arg(
                    Arg::new(ARG_RELEASE)
                        .long("release")
                        .action(ArgAction::SetTrue)
                        .help("Enable Cranelift speed optimization"),
                ),
        )
        .subcommand(
            Command::new(COMMAND_RUN)
                .about("Build and execute dist/program with restricted external access")
                .arg(
                    Arg::new(ARG_RESTRICTED)
                        .long("restricted")
                        .action(ArgAction::SetTrue)
                        .help("Select explicit restricted execution"),
                )
                .arg(
                    Arg::new(ARG_ALLOW)
                        .long("allow")
                        .value_name("CAPABILITY")
                        .action(ArgAction::Append)
                        .help("Grant one manifest capability: network, filesystem_read, filesystem_write, env or process"),
                )
                .arg(
                    Arg::new(ARG_PROGRAM_ARGS)
                        .value_name("ARGS")
                        .num_args(0..)
                        .trailing_var_arg(true)
                        .allow_hyphen_values(true)
                        .help("Arguments passed to the program after `--`"),
                ),
        )
        .subcommand(
            Command::new(COMMAND_FMT)
                .about("Format project Scatto sources")
                .arg(
                    Arg::new(ARG_CHECK)
                        .long("check")
                        .action(ArgAction::SetTrue)
                        .help("Report files that differ without writing"),
                ),
        )
        .subcommand(Command::new(COMMAND_TEST).about("Build and run project tests"))
        .subcommand(
            Command::new(COMMAND_DOCTOR)
                .about("Inspect local toolchain and project health without changing state")
                .arg(
                    Arg::new(ARG_JSON)
                        .long("json")
                        .action(ArgAction::SetTrue)
                        .help("Write the schema-v1 doctor report to stdout"),
                )
                .arg(
                    Arg::new(ARG_VERBOSE)
                        .long("verbose")
                        .action(ArgAction::SetTrue)
                        .help("Include detailed evidence in human output"),
                ),
        )
        .subcommand(
            Command::new(COMMAND_CLI)
                .about("Discover commands provided by the running executable")
                .subcommand_required(true)
                .arg_required_else_help(true)
                .subcommand(
                    Command::new(COMMAND_SEARCH)
                        .about("Search actual commands and flags without executing a task")
                        .arg(
                            Arg::new(ARG_QUERY)
                                .value_name("QUERY")
                                .required(true)
                                .allow_hyphen_values(true)
                                .value_parser(discovery::parse_query)
                                .help("Task or command terms (at most 4096 UTF-8 bytes)"),
                        )
                        .arg(
                            Arg::new(ARG_JSON)
                                .long("json")
                                .action(ArgAction::SetTrue)
                                .help("Write the schema-v1 command search report to stdout"),
                        )
                        .arg(
                            Arg::new(ARG_LIMIT)
                                .long("limit")
                                .value_name("N")
                                .default_value("10")
                                .value_parser(discovery::parse_limit)
                                .help("Return between 1 and 50 ranked commands"),
                        ),
                ),
        )
        .subcommand(Command::new(COMMAND_LSP).about("Run the Scatto language server on stdio"))
        .subcommand(
            Command::new(COMMAND_NEW)
                .about("Create a new Scatto project")
                .arg(
                    Arg::new(ARG_NAME)
                        .required(true)
                        .help("Lowercase project directory and package name"),
                ),
        )
}

pub fn run<I, T>(args: I, stdout: &mut impl Write, stderr: &mut impl Write) -> io::Result<u8>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let matches = match command().try_get_matches_from(args) {
        Ok(matches) => matches,
        Err(error) => {
            let exit_code = match error.kind() {
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => 0,
                _ => EXIT_USAGE,
            };
            if exit_code == 0 {
                stdout.write_all(error.to_string().as_bytes())?;
            } else {
                stderr.write_all(error.to_string().as_bytes())?;
            }
            return Ok(exit_code);
        }
    };

    if matches.get_flag(ARG_VERSION) {
        if matches.subcommand().is_some() {
            command().write_help(stderr)?;
            return Ok(EXIT_USAGE);
        }
        let info = VersionInfo::current();
        if matches.get_flag(ARG_JSON) {
            let json = info
                .json()
                .map_err(|error| io::Error::other(format!("cannot serialize version: {error}")))?;
            writeln!(stdout, "{json}")?;
        } else {
            writeln!(stdout, "{}", info.plain())?;
        }
        return Ok(0);
    }

    match matches.subcommand() {
        Some((COMMAND_CHECK, matches)) => run_check(matches.get_flag(ARG_JSON), stdout, stderr),
        Some((COMMAND_BUILD, matches)) => run_build(matches.get_flag(ARG_RELEASE), stdout, stderr),
        Some((COMMAND_RUN, matches)) => run_program(matches, stdout, stderr),
        Some((COMMAND_FMT, matches)) => run_format(matches.get_flag(ARG_CHECK), stdout, stderr),
        Some((COMMAND_TEST, _)) => run_tests(stdout, stderr),
        Some((COMMAND_DOCTOR, matches)) => doctor::run(
            matches.get_flag(ARG_JSON),
            matches.get_flag(ARG_VERBOSE),
            stdout,
        ),
        Some((COMMAND_CLI, matches)) => match matches.subcommand() {
            Some((COMMAND_SEARCH, matches)) => discovery::run(
                matches.get_one::<String>(ARG_QUERY).map(String::as_str),
                matches.get_flag(ARG_JSON),
                matches.get_one::<u8>(ARG_LIMIT).copied().unwrap_or(10),
                stdout,
                stderr,
            ),
            _ => {
                command().write_help(stderr)?;
                Ok(EXIT_USAGE)
            }
        },
        Some((COMMAND_LSP, _)) => run_lsp(stderr),
        Some((COMMAND_NEW, matches)) => run_new(
            matches.get_one::<String>(ARG_NAME).map(String::as_str),
            stdout,
            stderr,
        ),
        _ => {
            command().write_help(stderr)?;
            Ok(EXIT_USAGE)
        }
    }
}

fn run_lsp(stderr: &mut impl Write) -> io::Result<u8> {
    match scatto_lsp::run_stdio() {
        Ok(()) => Ok(0),
        Err(error) => {
            writeln!(stderr, "scatto lsp: {error}")?;
            Ok(EXIT_INTERNAL)
        }
    }
}

fn run_check(json: bool, stdout: &mut impl Write, stderr: &mut impl Write) -> io::Result<u8> {
    let Some(project) = open_project(stderr)? else {
        return Ok(EXIT_USAGE);
    };
    let checked = match project.check() {
        Ok(checked) => checked,
        Err(error) => return write_project_error(&error, stderr),
    };
    if json {
        let value = checked
            .report()
            .to_json()
            .map_err(|error| io::Error::other(format!("cannot serialize diagnostics: {error}")))?;
        writeln!(stdout, "{value}")?;
    } else if !checked.report().diagnostics().is_empty() {
        stderr.write_all(checked.report().render_human().as_bytes())?;
    }
    if checked.success() {
        Ok(0)
    } else {
        Ok(EXIT_DIAGNOSTIC)
    }
}

fn run_build(release: bool, _stdout: &mut impl Write, stderr: &mut impl Write) -> io::Result<u8> {
    let Some(project) = open_project(stderr)? else {
        return Ok(EXIT_USAGE);
    };
    let options = match build_options(release) {
        Ok(options) => options,
        Err(message) => {
            writeln!(stderr, "scatto: {message}")?;
            return Ok(EXIT_USAGE);
        }
    };
    match project.build(&options) {
        Ok(output) => {
            write_benchmark_timings(&output)?;
            Ok(0)
        }
        Err(error) => write_build_error(&error, stderr),
    }
}

fn write_benchmark_timings(output: &scatto_build::BuildOutput) -> io::Result<()> {
    let Some(path) = env::var_os(BENCH_TIMINGS_ENV) else {
        return Ok(());
    };
    let timings = output.timings;
    let value = serde_json::json!({
        "schema_version": 1,
        "cache_hit": output.cache_hit,
        "cache_corruption_recovered": output.cache_corruption_recovered,
        "phases_ms": {
            "check": duration_ms(timings.check),
            "cache_lookup": duration_ms(timings.cache_lookup),
            "mir": duration_ms(timings.mir),
            "codegen": duration_ms(timings.codegen),
            "object_write": duration_ms(timings.object_write),
            "link": duration_ms(timings.link),
            "cache_publish": duration_ms(timings.cache_publish),
            "total": duration_ms(timings.total),
        }
    });
    let bytes = serde_json::to_vec(&value)
        .map_err(|error| io::Error::other(format!("cannot serialize build timings: {error}")))?;
    fs::write(path, bytes)
}

fn duration_ms(duration: Option<Duration>) -> Option<f64> {
    duration.map(|duration| duration.as_secs_f64() * 1000.0)
}

fn run_program(
    matches: &clap::ArgMatches,
    _stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let Some(project) = open_project(stderr)? else {
        return Ok(EXIT_USAGE);
    };
    let options = match build_options(false) {
        Ok(options) => options,
        Err(message) => {
            writeln!(stderr, "scatto: {message}")?;
            return Ok(EXIT_USAGE);
        }
    };
    let mut policy = RunPolicy::restricted();
    for value in matches.get_many::<String>(ARG_ALLOW).into_iter().flatten() {
        let Some(capability) = Capability::from_name(value) else {
            writeln!(
                stderr,
                "scatto: unknown permission `{value}`; expected network, filesystem_read, filesystem_write, env or process"
            )?;
            return Ok(EXIT_USAGE);
        };
        policy.grant(capability);
    }
    let arguments = matches
        .get_many::<String>(ARG_PROGRAM_ARGS)
        .into_iter()
        .flatten()
        .map(OsString::from)
        .collect::<Vec<_>>();
    match project.run(&options, &policy, &arguments) {
        Ok(output) => Ok(output.exit_code),
        Err(error) => write_build_error(&error, stderr),
    }
}

fn run_format(
    check_only: bool,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let Some(project) = open_project(stderr)? else {
        return Ok(EXIT_USAGE);
    };
    match project.format(check_only) {
        Ok(output) => {
            if check_only && !output.clean() {
                for path in output.changed {
                    writeln!(stdout, "{path}")?;
                }
                Ok(EXIT_DIAGNOSTIC)
            } else {
                Ok(0)
            }
        }
        Err(error) => write_build_error(&error, stderr),
    }
}

fn run_tests(stdout: &mut impl Write, stderr: &mut impl Write) -> io::Result<u8> {
    let Some(project) = open_project(stderr)? else {
        return Ok(EXIT_USAGE);
    };
    let options = match build_options(false) {
        Ok(options) => options,
        Err(message) => {
            writeln!(stderr, "scatto: {message}")?;
            return Ok(EXIT_USAGE);
        }
    };
    match project.test(&options) {
        Ok(report) => {
            write_test_report(&project, &report, stdout, stderr)?;
            if report.success() {
                Ok(0)
            } else {
                Ok(EXIT_DIAGNOSTIC)
            }
        }
        Err(error) => write_build_error(&error, stderr),
    }
}

fn run_new(name: Option<&str>, stdout: &mut impl Write, stderr: &mut impl Write) -> io::Result<u8> {
    let Some(name) = name else {
        writeln!(stderr, "scatto: project name is required")?;
        return Ok(EXIT_USAGE);
    };
    let parent = match env::current_dir() {
        Ok(parent) => parent,
        Err(error) => {
            writeln!(
                stderr,
                "scatto: cannot determine current directory: {error}"
            )?;
            return Ok(EXIT_INTERNAL);
        }
    };
    match create_project(&parent, name) {
        Ok(_) => {
            writeln!(stdout, "created {name}")?;
            Ok(0)
        }
        Err(error) => {
            writeln!(stderr, "scatto: {error}")?;
            Ok(error.exit_code())
        }
    }
}

fn write_test_report(
    project: &Project,
    report: &TestReport,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<()> {
    if report.results.is_empty() {
        writeln!(stdout, "no tests found")?;
        return Ok(());
    }
    for result in &report.results {
        if result.passed {
            writeln!(stdout, "test {} ... ok", result.id)?;
            continue;
        }
        if result.timed_out {
            writeln!(
                stderr,
                "test {} ... FAILED (timed out after {} ms)",
                result.id,
                project.manifest().test_timeout_ms()
            )?;
        } else {
            let exit = result.exit_code.map_or_else(
                || "no exit status".to_owned(),
                |code| format!("exit {code}"),
            );
            writeln!(stderr, "test {} ... FAILED ({exit})", result.id)?;
        }
        writeln!(
            stderr,
            "  stdout: {}{}",
            quote_output(&result.stdout),
            if result.stdout_truncated {
                " (truncated)"
            } else {
                ""
            }
        )?;
        writeln!(
            stderr,
            "  stderr: {}{}",
            quote_output(&result.stderr),
            if result.stderr_truncated {
                " (truncated)"
            } else {
                ""
            }
        )?;
    }
    if report.success() {
        writeln!(stdout, "{} tests passed", report.passed())?;
    } else {
        writeln!(
            stderr,
            "{} passed; {} failed",
            report.passed(),
            report.failed()
        )?;
    }
    Ok(())
}

fn quote_output(text: &str) -> String {
    let mut escaped = String::from("\"");
    for character in text.chars() {
        escaped.extend(character.escape_default());
    }
    escaped.push('"');
    escaped
}

fn open_project(stderr: &mut impl Write) -> io::Result<Option<Project>> {
    let root = match env::current_dir() {
        Ok(root) => root,
        Err(error) => {
            writeln!(
                stderr,
                "scatto: cannot determine current directory: {error}"
            )?;
            return Ok(None);
        }
    };
    match Project::open(root) {
        Ok(project) => Ok(Some(project)),
        Err(error) => {
            write_project_error(&error, stderr)?;
            Ok(None)
        }
    }
}

fn build_options(release: bool) -> Result<BuildOptions, String> {
    let runtime_archive = configured_runtime_archive()?;
    let linker = configured_linker();
    let mut options = BuildOptions::new(linker, runtime_archive);
    options.profile = if release {
        BuildProfile::Release
    } else {
        BuildProfile::Debug
    };
    Ok(options)
}

fn configured_runtime_archive() -> Result<PathBuf, String> {
    let executable = env::current_exe()
        .map_err(|error| format!("cannot locate the compiler executable: {error}"))?;
    let explicit = env::var_os("SCATTO_RUNTIME_ARCHIVE").map(PathBuf::from);
    resolve_runtime_archive(explicit.as_deref(), &executable).map_err(|error| error.to_string())
}

fn configured_linker() -> PathBuf {
    env::var_os("CC")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("cc"))
}

fn write_project_error(error: &ProjectError, stderr: &mut impl Write) -> io::Result<u8> {
    writeln!(stderr, "scatto: {error}")?;
    Ok(EXIT_USAGE)
}

fn write_build_error(error: &BuildError, stderr: &mut impl Write) -> io::Result<u8> {
    if let Some(report) = error.diagnostics() {
        stderr.write_all(report.render_human().as_bytes())?;
    } else {
        writeln!(stderr, "scatto: {error}")?;
    }
    Ok(error.exit_code())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_command_is_a_usage_error() {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let code = run(["scatto", "unknown"], &mut stdout, &mut stderr).unwrap();

        assert_eq!(code, EXIT_USAGE);
        assert!(stdout.is_empty());
        assert!(!stderr.is_empty());
    }

    #[test]
    fn lsp_help_is_available_without_starting_the_server() {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let code = run(["scatto", "lsp", "--help"], &mut stdout, &mut stderr).unwrap();

        assert_eq!(code, 0);
        assert!(
            String::from_utf8(stdout)
                .unwrap()
                .contains("language server")
        );
        assert!(stderr.is_empty());
    }
}
