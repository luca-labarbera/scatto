mod metadata;

use std::env;
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::PathBuf;

use clap::{Arg, ArgAction, Command, error::ErrorKind};
use scatto_build::{
    BuildError, BuildOptions, BuildProfile, Project, ProjectError, resolve_runtime_archive,
};

pub use metadata::{
    ABI_VERSION, COMPILER_VERSION, EDITION, SCHEMA_VERSION, STD_VERSION, TARGET, VersionInfo,
};

pub const EXIT_DIAGNOSTIC: u8 = 1;
pub const EXIT_USAGE: u8 = 2;
pub const EXIT_INTERNAL: u8 = 70;

const ARG_VERSION: &str = "version";
const ARG_JSON: &str = "json";
const ARG_RELEASE: &str = "release";
const COMMAND_CHECK: &str = "check";
const COMMAND_BUILD: &str = "build";
const COMMAND_RUN: &str = "run";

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
        .subcommand(Command::new(COMMAND_RUN).about("Build and execute dist/program"))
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
        Some((COMMAND_RUN, _)) => run_program(stdout, stderr),
        _ => {
            command().write_help(stderr)?;
            Ok(EXIT_USAGE)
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
        Ok(_) => Ok(0),
        Err(error) => write_build_error(&error, stderr),
    }
}

fn run_program(_stdout: &mut impl Write, stderr: &mut impl Write) -> io::Result<u8> {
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
    match project.run(&options) {
        Ok(output) => Ok(output.exit_code),
        Err(error) => write_build_error(&error, stderr),
    }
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
    let executable = env::current_exe()
        .map_err(|error| format!("cannot locate the compiler executable: {error}"))?;
    let explicit = env::var_os("SCATTO_RUNTIME_ARCHIVE").map(PathBuf::from);
    let runtime_archive = resolve_runtime_archive(explicit.as_deref(), &executable)
        .map_err(|error| error.to_string())?;
    let linker = env::var_os("CC")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("cc"));
    let mut options = BuildOptions::new(linker, runtime_archive);
    options.profile = if release {
        BuildProfile::Release
    } else {
        BuildProfile::Debug
    };
    Ok(options)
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
}
