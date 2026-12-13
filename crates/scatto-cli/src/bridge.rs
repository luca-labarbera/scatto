use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use clap::{Arg, ArgMatches, Command};
use scatto_contracts::{Diagnostic, MAX_DOCUMENT_BYTES, ValidationReport, bridge, output};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{EXIT_DIAGNOSTIC, EXIT_USAGE};

pub(crate) fn command() -> Command {
    let path = |name, label| {
        Arg::new(name)
            .long(name)
            .value_parser(clap::value_parser!(PathBuf))
            .required(true)
            .value_name(label)
    };
    let idl = path("idl", "JSON");
    let source_command = |name, description| {
        Command::new(name)
            .about(description)
            .arg(idl.clone())
            .arg(Arg::new("lang").long("lang").required(true).value_parser([
                "scatto",
                "go",
                "scatto-worker",
                "go-host",
            ]))
            .arg(path("output", "DIR"))
    };
    Command::new("bridge")
        .about("Prepare a typed client or worker for the local process bridge")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(
            Command::new("plan")
                .about("Validate the interface and print its SHA-256 and methods")
                .arg(idl.clone()),
        )
        .subcommand(source_command(
            "generate",
            "Publish the selected typed binding in the output directory",
        ))
        .subcommand(source_command(
            "check",
            "Compare generated source with the interface without writing",
        ))
}

pub(crate) fn run(
    matches: &ArgMatches,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let Some((action, args)) = matches.subcommand() else {
        return Ok(EXIT_USAGE);
    };
    let Some(path) = args.get_one::<PathBuf>("idl") else {
        return Ok(EXIT_USAGE);
    };
    let bytes = match read_idl(path) {
        Ok(bytes) => bytes,
        Err(error) => {
            writeln!(
                stderr,
                "scatto bind bridge: cannot read {}: {error}",
                path.display()
            )?;
            return Ok(EXIT_USAGE);
        }
    };
    let report = match prepare(action, args, &bytes) {
        Ok(report) => report,
        Err(error) => {
            let diagnostics = [error];
            serde_json::to_writer(&mut *stdout, &ValidationReport::new(&diagnostics))?;
            writeln!(stdout)?;
            return Ok(EXIT_DIAGNOSTIC);
        }
    };
    writeln!(stdout, "{report}")?;
    Ok(0)
}

fn read_idl(path: &Path) -> io::Result<Vec<u8>> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(io::Error::other("expected a regular IDL file"));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_DOCUMENT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn error(code: &'static str, message: impl ToString) -> Diagnostic {
    Diagnostic {
        pointer: String::new(),
        code,
        message: message.to_string(),
    }
}

fn prepare(action: &str, args: &ArgMatches, bytes: &[u8]) -> Result<Value, Diagnostic> {
    let interface = bridge::parse(bytes)?;
    let source = checked_scatto(&interface.scatto_client(), "bridge.client")?;
    if action == "plan" {
        return Ok(interface.plan());
    }
    let (Some(language), Some(directory)) = (
        args.get_one::<String>("lang"),
        args.get_one::<PathBuf>("output"),
    ) else {
        return Err(error("bridge.arguments", "expected --lang and --output"));
    };
    let (name, source) = match language.as_str() {
        "scatto" => ("bridge.sctt", source),
        "go" => ("bridge.go", interface.go_worker()),
        "scatto-worker" => (
            "bridge.sctt",
            checked_scatto(&interface.scatto_worker()?, "bridge.worker")?,
        ),
        "go-host" => ("bridge.go", interface.go_host()?),
        _ => return Err(error("bridge.lang", "unknown binding target")),
    };
    let file = directory.join(name);
    let output_error = |reason| error("bridge.output", reason);
    match fs::symlink_metadata(directory) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Err(error("bridge.output", "expected a real output directory")),
        Err(reason) if reason.kind() == io::ErrorKind::NotFound => {
            if action == "check" {
                return Err(error("bridge.stale", format!("{name} is missing")));
            }
            if let Err(reason) = fs::create_dir(directory)
                && !(reason.kind() == io::ErrorKind::AlreadyExists
                    && fs::symlink_metadata(directory).is_ok_and(|metadata| metadata.is_dir()))
            {
                return Err(output_error(reason));
            }
        }
        Err(reason) => return Err(output_error(reason)),
    }
    if action == "generate" {
        output::publish_source(&file, &source).map_err(output_error)?;
    } else if !output::source_matches(&file, &source).map_err(output_error)? {
        return Err(error(
            "bridge.stale",
            format!("{name} is missing, modified or stale"),
        ));
    }
    Ok(json!({
        "schema_version": 1,
        "action": action,
        "lang": language,
        "file": name,
        "idl_sha256": interface.digest(),
        "source_sha256": format!("{:x}", Sha256::digest(source.as_bytes())),
    }))
}

fn checked_scatto(source: &str, code: &'static str) -> Result<String, Diagnostic> {
    let source = scatto_fmt::format(source)
        .map_err(|_| error(code, "choose record and field names valid in Scatto"))?;
    scatto_build::check_generated_module(&source).map_err(|reason| error(code, reason))?;
    Ok(source)
}
