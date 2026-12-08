use std::io;

mod harness;

pub use harness::{CommandOutcome, ProcessError, TestWorkspace, run_command_with_timeout};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedRun {
    pub exit_code: u8,
    pub stdout: String,
    pub stderr: String,
}

pub fn run_cli(args: &[&str]) -> io::Result<CapturedRun> {
    let mut argv = Vec::with_capacity(args.len() + 1);
    argv.push("scatto");
    argv.extend_from_slice(args);

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let exit_code = scatto_cli::run(argv, &mut stdout, &mut stderr)?;

    Ok(CapturedRun {
        exit_code,
        stdout: String::from_utf8(stdout)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?,
        stderr: String::from_utf8(stderr)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    #[test]
    fn version_json_matches_the_adr_contract() {
        let run = run_cli(&["--version", "--json"]).unwrap();

        assert_eq!(run.exit_code, 0);
        assert!(run.stderr.is_empty());
        assert!(run.stdout.ends_with('\n'));

        let value: Value = serde_json::from_str(&run.stdout).unwrap();
        let object = value.as_object().unwrap();
        let mut keys: Vec<_> = object.keys().map(String::as_str).collect();
        keys.sort_unstable();

        assert_eq!(
            keys,
            ["abi", "compiler", "edition", "schema", "std", "target"]
        );
        assert_eq!(object["compiler"], "0.3.0");
        assert_eq!(object["abi"], "0.57.0");
        assert_eq!(object["std"], "0.3.0");
        assert_eq!(object["schema"], 1);
        assert_eq!(object["edition"], "2026");
        assert_eq!(
            object["target"],
            env!("SCATTO_CONFORMANCE_TARGET"),
            "version target must be the Cargo build target"
        );
    }

    #[test]
    fn help_and_version_are_successful() {
        let help = run_cli(&["--help"]).unwrap();
        assert_eq!(help.exit_code, 0);
        assert!(help.stderr.is_empty());
        assert!(help.stdout.contains("Strict code. Instant feedback."));

        let version = run_cli(&["--version"]).unwrap();
        assert_eq!(version.exit_code, 0);
        assert!(version.stderr.is_empty());
        assert_eq!(version.stdout, "scatto 0.3.0\n");
    }

    #[test]
    fn unknown_and_incomplete_commands_exit_two() {
        for args in [
            vec!["unknown"],
            Vec::new(),
            vec!["--json"],
            vec!["--version", "--json", "extra"],
        ] {
            let run = run_cli(&args).unwrap();
            assert_eq!(run.exit_code, 2, "args {args:?}");
            assert!(run.stdout.is_empty(), "args {args:?}");
            assert!(!run.stderr.is_empty(), "args {args:?}");
        }
    }
}
