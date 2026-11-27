mod generator;
mod platform;
mod report;
mod runner;

use std::fs;
use std::path::PathBuf;

use clap::{Arg, ArgAction, Command};

use crate::report::{Profile, compare_reports, render_markdown, write_report};
use crate::runner::{BenchConfig, available_cases, run_selected};

fn main() {
    let matches = Command::new("scatto-bench")
        .about("Reproducible Scatto B0/B1 development harness")
        .arg_required_else_help(true)
        .subcommand(
            Command::new("list").about("List declared benchmark cases without executing them"),
        )
        .subcommand(
            Command::new("run")
                .about("Generate and measure trusted local workloads")
                .arg(
                    Arg::new("profile")
                        .long("profile")
                        .value_parser(["quick", "full"])
                        .default_value("quick"),
                )
                .arg(
                    Arg::new("case")
                        .long("case")
                        .action(ArgAction::Append)
                        .help("Run only this case id; repeat for multiple cases"),
                )
                .arg(
                    Arg::new("scatto")
                        .long("scatto")
                        .value_name("PATH")
                        .help("Release scatto executable (default: target/release/scatto)"),
                )
                .arg(
                    Arg::new("output")
                        .long("output")
                        .value_name("PATH")
                        .help("Write the JSON report to this explicit file"),
                )
                .arg(
                    Arg::new("runner-id")
                        .long("runner-id")
                        .default_value("local-development"),
                )
                .arg(
                    Arg::new("keep")
                        .long("keep")
                        .action(ArgAction::SetTrue)
                        .help("Keep the isolated benchmark workspaces"),
                ),
        )
        .subcommand(
            Command::new("compare")
                .about("Compare matching cases from two reports")
                .arg(Arg::new("baseline").long("baseline").required(true))
                .arg(Arg::new("candidate").long("candidate").required(true)),
        )
        .subcommand(
            Command::new("report")
                .about("Render a Markdown or normalized JSON report")
                .arg(Arg::new("input").long("input").required(true))
                .arg(
                    Arg::new("format")
                        .long("format")
                        .value_parser(["markdown", "json"])
                        .default_value("markdown"),
                )
                .arg(Arg::new("output").long("output")),
        )
        .get_matches();

    let exit = match matches.subcommand() {
        Some(("list", _)) => {
            for case in available_cases() {
                println!("{}\t{}", case.id, case.description);
            }
            0
        }
        Some(("run", matches)) => {
            let profile = match matches.get_one::<String>("profile").map(String::as_str) {
                Some("full") => Profile::Full,
                _ => Profile::Quick,
            };
            let selected: Vec<String> = matches
                .get_many::<String>("case")
                .map(|values| values.cloned().collect())
                .unwrap_or_default();
            let scatto = matches
                .get_one::<String>("scatto")
                .map(PathBuf::from)
                .unwrap_or_else(|| root().join("target/release/scatto"));
            let output = matches.get_one::<String>("output").map(PathBuf::from);
            let runner_id = matches
                .get_one::<String>("runner-id")
                .map(String::as_str)
                .unwrap_or("local-development");
            let config = BenchConfig {
                profile,
                scatto,
                runner_id: runner_id.to_owned(),
                selected,
                keep: matches.get_flag("keep"),
            };
            match run_selected(config) {
                Ok(report) => match write_report(report, output.as_deref()) {
                    Ok(()) => 0,
                    Err(error) => {
                        eprintln!("scatto-bench: {error}");
                        1
                    }
                },
                Err(error) => {
                    eprintln!("scatto-bench: {error}");
                    1
                }
            }
        }
        Some(("compare", matches)) => {
            let baseline = matches.get_one::<String>("baseline").expect("required");
            let candidate = matches.get_one::<String>("candidate").expect("required");
            match compare_reports(baseline, candidate) {
                Ok(value) => {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&value)
                            .expect("comparison output is serializable")
                    );
                    0
                }
                Err(error) => {
                    eprintln!("scatto-bench: {error}");
                    1
                }
            }
        }
        Some(("report", matches)) => {
            let input = matches.get_one::<String>("input").expect("required");
            let format = matches
                .get_one::<String>("format")
                .map(String::as_str)
                .unwrap_or("markdown");
            let rendered = match format {
                "json" => fs::read_to_string(input).map_err(|error| error.to_string()),
                _ => render_markdown(input),
            };
            match rendered {
                Ok(text) => {
                    if let Some(path) = matches.get_one::<String>("output") {
                        match fs::write(path, text) {
                            Ok(()) => 0,
                            Err(error) => {
                                eprintln!("scatto-bench: {error}");
                                1
                            }
                        }
                    } else {
                        print!("{text}");
                        0
                    }
                }
                Err(error) => {
                    eprintln!("scatto-bench: {error}");
                    1
                }
            }
        }
        _ => 2,
    };
    std::process::exit(exit);
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}
