use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Arg, ArgAction, Command, value_parser};
use scatto_release::{PackageOptions, package, smoke};

fn main() -> ExitCode {
    let matches = Command::new("scatto-release")
        .about("Build and smoke-test Scatto host release archives")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(
            Command::new("package")
                .about("Build the host toolchain archive, target kit and SHA-256 manifest")
                .arg(
                    Arg::new("compiler")
                        .long("compiler")
                        .value_name("PATH")
                        .required(true)
                        .value_parser(value_parser!(PathBuf)),
                )
                .arg(
                    Arg::new("formatter")
                        .long("formatter")
                        .value_name("PATH")
                        .help("Native Scatto layout renderer for the host toolchain")
                        .value_parser(value_parser!(PathBuf)),
                )
                .arg(
                    Arg::new("runtime")
                        .long("runtime")
                        .value_name("PATH")
                        .required(true)
                        .value_parser(value_parser!(PathBuf)),
                )
                .arg(
                    Arg::new("net-adapter")
                        .long("net-adapter")
                        .value_name("PATH")
                        .value_parser(value_parser!(PathBuf)),
                )
                .arg(
                    Arg::new("http-server-adapter")
                        .long("http-server-adapter")
                        .value_name("PATH")
                        .value_parser(value_parser!(PathBuf)),
                )
                .arg(
                    Arg::new("sqlite-adapter")
                        .long("sqlite-adapter")
                        .value_name("PATH")
                        .help("Optional SQLite static archive (libscatto_sqlite_adapter.a) with adjacent .metadata.json sidecar (target, ABI v6, SHA-256)")
                        .value_parser(value_parser!(PathBuf)),
                )
                .arg(
                    Arg::new("compress-adapter")
                        .long("compress-adapter")
                        .value_name("PATH")
                        .help("Optional gzip/zlib static adapter archive")
                        .value_parser(value_parser!(PathBuf)),
                )
                .arg(
                    Arg::new("with-outbox")
                        .long("with-outbox")
                        .help("Include the generic SQLite outbox in an offline registry")
                        .requires("sqlite-adapter")
                        .action(ArgAction::SetTrue),
                )
                .arg(
                    Arg::new("source-root")
                        .long("source-root")
                        .value_name("DIR")
                        .required(true)
                        .value_parser(value_parser!(PathBuf)),
                )
                .arg(
                    Arg::new("output")
                        .long("output")
                        .value_name("DIR")
                        .required(true)
                        .value_parser(value_parser!(PathBuf)),
                )
                .arg(
                    Arg::new("source-commit")
                        .long("source-commit")
                        .value_name("SHA")
                        .required(true),
                )
                .arg(
                    Arg::new("sbom-created")
                        .long("sbom-created")
                        .value_name("TIMESTAMP")
                        .help(
                            "Pin the SPDX creationInfo.created value (YYYY-MM-DDTHH:MM:SSZ); \
                             defaults to SOURCE_DATE_EPOCH or the source commit time",
                        ),
                ),
        )
        .subcommand(
            Command::new("smoke")
                .about("Extract a toolchain archive and run it without Cargo or RUSTUP_HOME")
                .arg(
                    Arg::new("archive")
                        .long("archive")
                        .value_name("PATH")
                        .required(true)
                        .value_parser(value_parser!(PathBuf)),
                )
                .arg(
                    Arg::new("work-dir")
                        .long("work-dir")
                        .value_name("DIR")
                        .required(true)
                        .value_parser(value_parser!(PathBuf)),
                ),
        )
        .get_matches();

    let result = match matches.subcommand() {
        Some(("package", values)) => package(&PackageOptions {
            formatter: values.get_one::<PathBuf>("formatter").cloned(),
            compiler: values
                .get_one::<PathBuf>("compiler")
                .expect("required compiler")
                .clone(),
            runtime: values
                .get_one::<PathBuf>("runtime")
                .expect("required runtime")
                .clone(),
            net_adapter: values.get_one::<PathBuf>("net-adapter").cloned(),
            http_server_adapter: values.get_one::<PathBuf>("http-server-adapter").cloned(),
            sqlite_adapter: values.get_one::<PathBuf>("sqlite-adapter").cloned(),
            compress_adapter: values.get_one::<PathBuf>("compress-adapter").cloned(),
            with_outbox: values.get_flag("with-outbox"),
            source_root: values
                .get_one::<PathBuf>("source-root")
                .expect("required source root")
                .clone(),
            output: values
                .get_one::<PathBuf>("output")
                .expect("required output")
                .clone(),
            source_commit: values
                .get_one::<String>("source-commit")
                .expect("required source commit")
                .clone(),
            sbom_created: values.get_one::<String>("sbom-created").cloned(),
        })
        .and_then(|outcome| {
            serde_json::to_string_pretty(&outcome)
                .map_err(|error| scatto_release::ReleaseError::from_message(error.to_string()))
        }),
        Some(("smoke", values)) => smoke(
            values
                .get_one::<PathBuf>("archive")
                .expect("required archive"),
            values
                .get_one::<PathBuf>("work-dir")
                .expect("required work directory"),
        )
        .and_then(|outcome| {
            serde_json::to_string_pretty(&outcome)
                .map_err(|error| scatto_release::ReleaseError::from_message(error.to_string()))
        }),
        _ => unreachable!("clap requires a subcommand"),
    };

    match result {
        Ok(json) => {
            println!("{json}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("scatto-release: {error}");
            ExitCode::from(1)
        }
    }
}
