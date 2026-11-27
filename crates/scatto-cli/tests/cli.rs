use std::process::{Command, Output};

use serde_json::Value;

fn scatto(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_scatto"))
        .args(args)
        .output()
        .expect("scatto process must start")
}

#[test]
fn version_json_is_machine_readable_and_clean() {
    let output = scatto(&["--version", "--json"]);

    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());

    let text = String::from_utf8(output.stdout).expect("version output must be UTF-8");
    assert!(text.ends_with('\n'));
    let value: Value = serde_json::from_str(&text).expect("version output must be JSON");
    let object = value.as_object().expect("version output must be an object");
    let mut keys: Vec<_> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();

    assert_eq!(
        keys,
        ["abi", "compiler", "edition", "schema", "std", "target"]
    );
    assert_eq!(object["compiler"], "0.1.0");
    assert_eq!(object["abi"], "0.1.0");
    assert_eq!(object["std"], "0.1.0");
    assert_eq!(object["schema"], 1);
    assert_eq!(object["edition"], "2026");
    assert!(object["target"].is_string());
}

#[test]
fn plain_version_and_help_succeed() {
    let version = scatto(&["--version"]);
    assert_eq!(version.status.code(), Some(0));
    assert!(version.stderr.is_empty());
    assert_eq!(String::from_utf8(version.stdout).unwrap(), "scatto 0.1.0\n");

    let help = scatto(&["--help"]);
    assert_eq!(help.status.code(), Some(0));
    assert!(help.stderr.is_empty());
    let help_text = String::from_utf8(help.stdout).unwrap();
    assert!(help_text.contains("Strict code. Instant feedback."));
    assert!(help_text.contains("--version"));
}

#[test]
fn invalid_commands_exit_two() {
    for args in [
        vec!["unknown"],
        vec!["--json"],
        vec!["--version", "--unexpected"],
    ] {
        let output = scatto(&args);
        assert_eq!(
            output.status.code(),
            Some(2),
            "args {args:?} must be a usage error"
        );
        assert!(output.stdout.is_empty(), "args {args:?} wrote to stdout");
        assert!(!output.stderr.is_empty(), "args {args:?} wrote no error");
    }
}
