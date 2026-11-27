mod metadata;

use std::ffi::OsString;
use std::io::{self, Write};

use clap::{Arg, ArgAction, Command, error::ErrorKind};

pub use metadata::{
    ABI_VERSION, COMPILER_VERSION, EDITION, SCHEMA_VERSION, STD_VERSION, TARGET, VersionInfo,
};

pub const EXIT_DIAGNOSTIC: u8 = 1;
pub const EXIT_USAGE: u8 = 2;
pub const EXIT_INTERNAL: u8 = 70;

const ARG_VERSION: &str = "version";
const ARG_JSON: &str = "json";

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

    if !matches.get_flag(ARG_VERSION) {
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

    Ok(0)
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
