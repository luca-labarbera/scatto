mod adapter;
mod audit;
mod bind;
mod bridge;
mod discovery;
mod doc;
mod doctor;
mod explain;
mod mcp;
mod metadata;
mod recipes;
mod rewrite;
mod search;
mod semantic;
mod skills;

use std::env;
use std::ffi::OsString;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::{Arg, ArgAction, Command, error::ErrorKind};
use scatto_build::{
    BuildError, BuildOptions, BuildProfile, FormatEngine, Project, ProjectError, RunPolicy,
    TestReport, add_dependency, context as semantic_context, create_project, fetch_dependencies,
    impact as semantic_impact, inspect as semantic_inspect, parse_add_argument, propose_fix,
    references as semantic_references, remove_dependency, resolve_compress_adapter_archive,
    resolve_http_server_adapter_archive, resolve_net_adapter_archive, resolve_runtime_archive,
    resolve_sqlite_adapter_archive, test_plan, update_dependencies,
};
use scatto_contracts::{
    MAX_DOCUMENT_BYTES, ValidationReport, contract_hash, diff as contract_diff,
    emit_typescript_bundle,
    output::{SdkOutputState, inspect_typescript, publish_openapi, publish_typescript},
    parse_and_validate,
};
use scatto_effects::Capability;
use scatto_package::ResolverEnvironment;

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
const ARG_ENGINE: &str = "engine";
const ARG_NAME: &str = "name";
const ARG_RESTRICTED: &str = "restricted";
const ARG_ALLOW: &str = "allow";
const ARG_PROGRAM_ARGS: &str = "args";
const ARG_VERBOSE: &str = "verbose";
const ARG_RECIPE_ID: &str = "recipe-id";
const ARG_QUERY: &str = "query";
const ARG_COMMAND: &str = "command";
const ARG_CODE: &str = "code";
const ARG_LIMIT: &str = "limit";
const ARG_CURSOR: &str = "cursor";
const ARG_OFFLINE: &str = "offline";
const ARG_LOCKED: &str = "locked";
const ARG_PACKAGE: &str = "package";
const ARG_BYTES: &str = "bytes";
const ARG_DRY_RUN: &str = "dry-run";
const ARG_STRICT: &str = "strict";
const ARG_FORMAT: &str = "format";
const ARG_OUTPUT: &str = "output";
const ARG_SCHEMA_VERSION: &str = "schema-version";
const ARG_REVISION: &str = "revision";
const ARG_PAGE: &str = "page";
const ARG_HOLE: &str = "hole";
const ARG_SYMBOL: &str = "symbol";
const ARG_COMPACT: &str = "compact";
const ARG_SAFE: &str = "safe";
const ARG_AFFECTED: &str = "affected";
const ARG_CHANGED: &str = "changed";
const ARG_PLAN: &str = "plan";
const ARG_FROM: &str = "from";
const ARG_SOURCE: &str = "source";
const ARG_MODE: &str = "mode";
const ARG_MODULE: &str = "module";
const ARG_CONVERTED: &str = "converted";
const ARG_APPROVE_EXECUTION: &str = "approve-execution";
const ARG_FIXTURES: &str = "fixtures";
const ARG_MANIFEST: &str = "manifest";
const ARG_PACKAGE_ROOT: &str = "package-root";
const ARG_TARGET: &str = "target";
const ARG_BRIDGE_ABI: &str = "bridge-abi";
const ARG_REQUIRE_PROBE: &str = "require-probe";
const ARG_HEADER: &str = "header";
const ARG_POLICY: &str = "policy";
const ARG_GENERATED: &str = "generated";
const COMMAND_RECIPES: &str = "recipes";
const COMMAND_ASK: &str = "ask";
const COMMAND_CHECK: &str = "check";
const COMMAND_EXPLAIN: &str = "explain";
const COMMAND_INSPECT_HOLE: &str = "inspect-hole";
const COMMAND_CONTEXT: &str = "context";
const COMMAND_INSPECT: &str = "inspect";
const COMMAND_REFERENCES: &str = "references";
const COMMAND_IMPACT: &str = "impact";
const COMMAND_MCP: &str = "mcp";
const COMMAND_FIX: &str = "fix";
const COMMAND_TEST_PLAN: &str = "test-plan";
const COMMAND_BUILD: &str = "build";
const COMMAND_RUN: &str = "run";
const COMMAND_NEW: &str = "new";
const COMMAND_FMT: &str = "fmt";
const COMMAND_TEST: &str = "test";
const COMMAND_LSP: &str = "lsp";
const COMMAND_DOCTOR: &str = "doctor";
const COMMAND_CLI: &str = "cli";
const COMMAND_SEARCH: &str = "search";
const COMMAND_SCHEMA: &str = "schema";
const COMMAND_SKILLS: &str = "skills";
const COMMAND_SHOW: &str = "show";
const COMMAND_EXPORT: &str = "export";
const COMMAND_ADD: &str = "add";
const COMMAND_REMOVE: &str = "remove";
const COMMAND_UPDATE: &str = "update";
const COMMAND_FETCH: &str = "fetch";
const COMMAND_CACHE: &str = "cache";
const COMMAND_STATS: &str = "stats";
const COMMAND_LIMIT: &str = "limit";
const COMMAND_PRUNE: &str = "prune";
const COMMAND_AUDIT: &str = "audit";
const COMMAND_DOC: &str = "doc";
const COMMAND_REWRITE: &str = "rewrite";
const COMMAND_SCAN: &str = "scan";
const COMMAND_PLAN: &str = "plan";
const COMMAND_REPORT: &str = "report";
const COMMAND_CONVERT: &str = "convert";
const COMMAND_VERIFY: &str = "verify";
const COMMAND_CONTRACT: &str = "contract";
const COMMAND_ADAPTER: &str = "adapter";
const COMMAND_BIND: &str = "bind";
const COMMAND_GENERATE: &str = "generate";
const COMMAND_VALIDATE: &str = "validate";
const COMMAND_PIN: &str = "pin";
const COMMAND_EXPORT_REGISTRY: &str = "export-registry";
const COMMAND_UNPIN: &str = "unpin";
const ARG_OLD_CONTRACT: &str = "old-contract";
const ARG_NEW_CONTRACT: &str = "new-contract";
const BENCH_TIMINGS_ENV: &str = "SCATTO_BENCH_TIMINGS_PATH";

fn recipe_json_flag() -> Arg {
    Arg::new(ARG_JSON)
        .long("json")
        .action(ArgAction::SetTrue)
        .help("Write the schema-v1 recipe report to stdout")
}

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
                )
                .arg(
                    Arg::new(ARG_SCHEMA_VERSION)
                        .long("schema-version")
                        .value_name("VERSION")
                        .value_parser(["1", "2"])
                        .default_value("1")
                        .requires(ARG_JSON)
                        .help("Select diagnostic schema v1 (default) or v2 with holes"),
                )
                .arg(offline_flag())
                .arg(locked_flag()),
        )
        .subcommand(
            Command::new(COMMAND_EXPLAIN)
                .about("Explain one stable diagnostic code without checking a project")
                .arg(
                    Arg::new(ARG_CODE)
                        .value_name("CODE")
                        .required(true)
                        .help("Stable diagnostic code in E followed by four digits form"),
                )
                .arg(
                    Arg::new(ARG_JSON)
                        .long("json")
                        .action(ArgAction::SetTrue)
                        .help("Write the schema-v1 diagnostic explanation to stdout"),
                ),
        )
        .subcommand(
            Command::new(COMMAND_INSPECT_HOLE)
                .about("Inspect one typed hole and its checked semantic context")
                .arg(
                    Arg::new(ARG_HOLE)
                        .value_name("ID")
                        .required(true)
                        .help("Public hole ID in module#ordinal form"),
                )
                .arg(
                    Arg::new(ARG_JSON)
                        .long("json")
                        .action(ArgAction::SetTrue)
                        .required(true)
                        .help("Write the schema-v1 hole inspection report to stdout"),
                )
                .arg(
                    Arg::new(ARG_REVISION)
                        .long("revision")
                        .value_name("HASH")
                        .help("Reject the query unless the project revision still matches"),
                )
                .arg(
                    Arg::new(ARG_PAGE)
                        .long("page")
                        .value_name("TOKEN")
                        .help("Continue a revision-bound candidate page"),
                )
                .arg(
                    Arg::new(ARG_LIMIT)
                        .long("limit")
                        .value_name("N")
                        .default_value("200")
                        .value_parser(semantic::parse_limit)
                        .help("Return between 1 and 200 candidates"),
                ),
        )
        .subcommand(
            Command::new(COMMAND_CONTEXT)
                .about("Inspect the project's checked module and signature context")
                .arg(
                    Arg::new(ARG_JSON)
                        .long("json")
                        .action(ArgAction::SetTrue)
                        .required(true)
                        .help("Write the schema-v1 semantic context report to stdout"),
                )
                .arg(
                    Arg::new(ARG_COMPACT)
                        .long("compact")
                        .action(ArgAction::SetTrue)
                        .help("Omit dependency archive hashes from the compact report"),
                )
                .arg(
                    Arg::new(ARG_REVISION)
                        .long("revision")
                        .value_name("HASH")
                        .help("Reject the query unless the project revision still matches"),
                )
                .arg(
                    Arg::new(ARG_PAGE)
                        .long("page")
                        .value_name("TOKEN")
                        .help("Continue a revision-bound context page"),
                )
                .arg(
                    Arg::new(ARG_LIMIT)
                        .long("limit")
                        .value_name("N")
                        .default_value("200")
                        .value_parser(semantic::parse_limit)
                        .help("Return between 1 and 200 symbols"),
                ),
        )
        .subcommand(
            Command::new(COMMAND_INSPECT)
                .about("Inspect one checked source symbol and its direct references")
                .arg(
                    Arg::new(ARG_SYMBOL)
                        .value_name("SYMBOL")
                        .required(true)
                        .help("Canonical symbol ID or unambiguous MODULE.SYMBOL"),
                )
                .arg(
                    Arg::new(ARG_JSON)
                        .long("json")
                        .action(ArgAction::SetTrue)
                        .required(true)
                        .help("Write the schema-v1 symbol report to stdout"),
                )
                .arg(
                    Arg::new(ARG_REVISION)
                        .long("revision")
                        .value_name("HASH")
                        .help("Reject the query unless the project revision still matches"),
                )
                .arg(
                    Arg::new(ARG_PAGE)
                        .long("page")
                        .value_name("TOKEN")
                        .help("Continue a revision-bound reference page"),
                )
                .arg(
                    Arg::new(ARG_LIMIT)
                        .long("limit")
                        .value_name("N")
                        .default_value("200")
                        .value_parser(semantic::parse_limit)
                        .help("Return between 1 and 200 direct references"),
                ),
        )
        .subcommand(
            Command::new(COMMAND_REFERENCES)
                .about("List checked references to one source symbol")
                .arg(
                    Arg::new(ARG_SYMBOL)
                        .value_name("SYMBOL")
                        .required(true)
                        .help("Canonical symbol ID or unambiguous MODULE.SYMBOL"),
                )
                .arg(
                    Arg::new(ARG_JSON)
                        .long("json")
                        .action(ArgAction::SetTrue)
                        .required(true)
                        .help("Write the schema-v1 references report to stdout"),
                )
                .arg(
                    Arg::new(ARG_REVISION)
                        .long("revision")
                        .value_name("HASH")
                        .help("Reject the query unless the project revision still matches"),
                )
                .arg(
                    Arg::new(ARG_PAGE)
                        .long("page")
                        .value_name("TOKEN")
                        .help("Continue a revision-bound reference page"),
                )
                .arg(
                    Arg::new(ARG_LIMIT)
                        .long("limit")
                        .value_name("N")
                        .default_value("200")
                        .value_parser(semantic::parse_limit)
                        .help("Return between 1 and 200 references"),
                ),
        )
        .subcommand(
            Command::new(COMMAND_IMPACT)
                .about("List direct and transitive source dependents of one symbol")
                .arg(
                    Arg::new(ARG_SYMBOL)
                        .value_name("SYMBOL")
                        .required(true)
                        .help("Canonical symbol ID or unambiguous MODULE.SYMBOL"),
                )
                .arg(
                    Arg::new(ARG_JSON)
                        .long("json")
                        .action(ArgAction::SetTrue)
                        .required(true)
                        .help("Write the schema-v1 impact report to stdout"),
                )
                .arg(
                    Arg::new(ARG_REVISION)
                        .long("revision")
                        .value_name("HASH")
                        .help("Reject the query unless the project revision still matches"),
                )
                .arg(
                    Arg::new(ARG_PAGE)
                        .long("page")
                        .value_name("TOKEN")
                        .help("Continue a revision-bound impact page"),
                )
                .arg(
                    Arg::new(ARG_LIMIT)
                        .long("limit")
                        .value_name("N")
                        .default_value("200")
                        .value_parser(semantic::parse_limit)
                        .help("Return between 1 and 200 dependents"),
                ),
        )
        .subcommand(
            Command::new(COMMAND_MCP)
                .about("Serve read-only semantic tools over MCP stdio"),
        )
        .subcommand(
            Command::new(COMMAND_FIX)
                .about("Propose compiler-supported source fixes without applying them")
                .arg(
                    Arg::new(ARG_SAFE)
                        .long("safe")
                        .action(ArgAction::SetTrue)
                        .required(true)
                        .help("Return only edits marked safe by the compiler"),
                )
                .arg(
                    Arg::new(ARG_DRY_RUN)
                        .long("dry-run")
                        .action(ArgAction::SetTrue)
                        .required(true)
                        .help("Required: never apply edits in this release"),
                )
                .arg(
                    Arg::new(ARG_JSON)
                        .long("json")
                        .action(ArgAction::SetTrue)
                        .required(true)
                        .help("Write the schema-v1 proposed-fix report to stdout"),
                )
                .arg(
                    Arg::new(ARG_REVISION)
                        .long("revision")
                        .value_name("HASH")
                        .help("Reject the proposal unless the project revision still matches"),
                ),
        )
        .subcommand(
            Command::new(COMMAND_TEST_PLAN)
                .about("Select tests affected by explicit changed paths without executing them")
                .arg(
                    Arg::new(ARG_CHANGED)
                        .long(ARG_CHANGED)
                        .value_name("PATH")
                        .action(ArgAction::Append)
                        .help("Changed project-relative path; repeat for multiple paths"),
                )
                .arg(
                    Arg::new(ARG_JSON)
                        .long("json")
                        .action(ArgAction::SetTrue)
                        .required(true)
                        .help("Write the schema-v1 test-plan report to stdout"),
                )
                .arg(
                    Arg::new(ARG_REVISION)
                        .long("revision")
                        .value_name("HASH")
                        .help("Reject the plan unless the project revision still matches"),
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
                )
                .arg(offline_flag())
                .arg(locked_flag()),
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
                    Arg::new(ARG_ENGINE)
                        .long(ARG_ENGINE)
                        .value_parser(["scatto", "rust"])
                        .help("Force a layout engine (default: automatic by project size)"),
                )
                .arg(
                    Arg::new(ARG_CHECK)
                        .long("check")
                        .action(ArgAction::SetTrue)
                        .help("Report files that differ without writing"),
                ),
        )
        .subcommand(
            Command::new(COMMAND_TEST)
                .about("Build and run project tests")
                .arg(
                    Arg::new(ARG_AFFECTED)
                        .long("affected")
                        .action(ArgAction::SetTrue)
                        .help("Run only tests selected by explicit changed paths"),
                )
                .arg(
                    Arg::new(ARG_CHANGED)
                        .long(ARG_CHANGED)
                        .value_name("PATH")
                        .action(ArgAction::Append)
                        .requires(ARG_AFFECTED)
                        .help("Changed project-relative path; repeat for multiple paths"),
                )
                .arg(
                    Arg::new(ARG_PLAN)
                        .long("plan")
                        .action(ArgAction::SetTrue)
                        .requires(ARG_AFFECTED)
                        .conflicts_with(ARG_JSON)
                        .help("Print the selected test IDs without executing them"),
                )
                .arg(
                    Arg::new(ARG_JSON)
                        .long("json")
                        .action(ArgAction::SetTrue)
                        .help("Write the schema-v1 test-plan report without executing tests"),
                ),
        )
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
            Command::new(COMMAND_CONTRACT)
                .about("Validate, compare and generate artifacts from portable service contracts")
                .subcommand_required(true)
                .arg_required_else_help(true)
                .subcommand(
                    Command::new("validate")
                        .about("Check an interface file against the portable service schema")
                        .arg(Arg::new(ARG_SOURCE).required(true).value_name("FILE")),
                )
                .subcommand(
                    Command::new("hash")
                        .about("Print the canonical SHA-256 identity of a validated interface")
                        .arg(Arg::new(ARG_SOURCE).required(true).value_name("FILE")),
                )
                .subcommand(
                    Command::new("diff")
                        .about("Check directional wire compatibility between old and new schemas")
                        .arg(Arg::new(ARG_OLD_CONTRACT).required(true).value_name("OLD_FILE"))
                        .arg(Arg::new(ARG_NEW_CONTRACT).required(true).value_name("NEW_FILE"))
                        .arg(Arg::new(ARG_STRICT).long(ARG_STRICT).action(ArgAction::SetTrue)),
                )
                .subcommand(
                    Command::new("openapi")
                        .about("Publish OpenAPI JSON without replacing existing output")
                        .arg(Arg::new(ARG_SOURCE).required(true).value_name("FILE"))
                        .arg(Arg::new(ARG_OUTPUT).long("out").required(true).value_name("FILE")),
                )
                .subcommand(
                    Command::new("sdk")
                        .about("Publish a guarded TypeScript SDK bundle to a new directory")
                        .arg(Arg::new(ARG_SOURCE).required(true).value_name("FILE"))
                        .arg(Arg::new(ARG_OUTPUT).long("out").required(true).value_name("DIR")),
                )
                .subcommand(
                    Command::new("check-sdk")
                        .about("Report whether an SDK directory is fresh, stale, or user-owned")
                        .arg(Arg::new(ARG_SOURCE).required(true).value_name("FILE"))
                        .arg(Arg::new(ARG_OUTPUT).long("dir").required(true).value_name("DIR")),
                ),
        )
        .subcommand(
            Command::new(COMMAND_ADAPTER)
                .about("Validate, pin and distribute native adapter packages")
                .subcommand_required(true)
                .arg_required_else_help(true)
                .subcommand(
                    Command::new(COMMAND_VALIDATE)
                        .about("Check manifest, target, bridge ABI, binary format, symbols and SHA-256")
                        .arg(
                            Arg::new(ARG_MANIFEST)
                                .required(true)
                                .value_name("MANIFEST"),
                        )
                        .arg(
                            Arg::new(ARG_PACKAGE_ROOT)
                                .long(ARG_PACKAGE_ROOT)
                                .required(true)
                                .value_name("DIR"),
                        )
                        .arg(
                            Arg::new(ARG_TARGET)
                                .long(ARG_TARGET)
                                .required(true)
                                .value_name("TRIPLE"),
                        )
                        .arg(
                            Arg::new(ARG_BRIDGE_ABI)
                                .long(ARG_BRIDGE_ABI)
                                .value_parser(clap::value_parser!(u32))
                                .value_name("VERSION"),
                        )
                        .arg(
                            Arg::new(ARG_REQUIRE_PROBE)
                                .long(ARG_REQUIRE_PROBE)
                                .action(ArgAction::SetTrue)
                                .help("Require a matching publisher ABI report for a C-ABI adapter"),
                        )
                        .arg(
                            Arg::new(ARG_JSON)
                                .long(ARG_JSON)
                                .action(ArgAction::SetTrue)
                                .help("Write the versioned adapter validation report"),
                        ),
                )
                .subcommand(
                    Command::new(COMMAND_PIN)
                        .about("Pin a validated native adapter from an installed package")
                        .arg(
                            Arg::new(ARG_PACKAGE)
                                .long(ARG_PACKAGE)
                                .required(true)
                                .value_name("SCOPE/NAME")
                                .help("Direct package dependency already present in the local cache"),
                        )
                        .arg(
                            Arg::new(ARG_MANIFEST)
                                .long(ARG_MANIFEST)
                                .required(true)
                                .value_name("RELATIVE_PATH")
                                .help("Native adapter manifest path inside the package"),
                        )
                        .arg(
                            Arg::new(ARG_TARGET)
                                .long(ARG_TARGET)
                                .required(true)
                                .value_name("TRIPLE")
                                .help("Expected native target triple"),
                        )
                        .arg(
                            Arg::new(ARG_BRIDGE_ABI)
                                .long(ARG_BRIDGE_ABI)
                                .value_parser(clap::value_parser!(u32))
                                .value_name("VERSION")
                                .help("Expected C-ABI version; omit for process adapters"),
                        ),
                )
                .subcommand(
                    Command::new(COMMAND_UNPIN)
                        .about("Remove a native adapter pin while keeping the package dependency")
                        .arg(
                            Arg::new(ARG_PACKAGE)
                                .long(ARG_PACKAGE)
                                .required(true)
                                .value_name("SCOPE/NAME")
                                .help("Direct package dependency with a native adapter pin"),
                        ),
                )
                .subcommand(
                    Command::new(COMMAND_EXPORT_REGISTRY)
                        .about("Export the project's locked package set for offline fetch")
                        .arg(
                            Arg::new(ARG_OUTPUT)
                                .long("out")
                                .required(true)
                                .value_name("NEW_DIR")
                                .value_parser(clap::value_parser!(PathBuf)),
                        ),
                ),
        )
        .subcommand(
            Command::new(COMMAND_BIND)
                .about("Inspect and prepare native library bindings")
                .subcommand_required(true)
                .arg_required_else_help(true)
                .subcommand(bridge::command())
                .subcommand(
                    bind::c_header_command(COMMAND_INSPECT, "Inventory C header declarations")
                        .arg(
                            Arg::new(ARG_JSON)
                                .long(ARG_JSON)
                                .action(ArgAction::SetTrue)
                                .help("Write the versioned declaration report"),
                        ),
                )
                .subcommand(
                    bind::c_header_command(COMMAND_PLAN, "Draft C ABI metadata from a header and policy")
                        .arg(
                            Arg::new(ARG_POLICY)
                                .long(ARG_POLICY)
                                .required(true)
                                .value_name("TOML")
                                .value_parser(clap::value_parser!(PathBuf)),
                        ),
                )
                .subcommand(bind::c_bundle_command(
                    COMMAND_GENERATE,
                    "Generate a reviewable scalar C facade from a saved plan",
                    ARG_OUTPUT,
                    "NEW_DIR",
                ))
                .subcommand(bind::c_bundle_verify_command(ARG_GENERATED))
                .subcommand(
                    Command::new(COMMAND_DOCTOR)
                        .about("Check pinned adapter hashes, target, bridge ABI and local cache")
                        .arg(
                            Arg::new(ARG_REQUIRE_PROBE)
                                .long(ARG_REQUIRE_PROBE)
                                .action(ArgAction::SetTrue)
                                .help("Require a matching publisher ABI report for each pinned C-ABI adapter"),
                        )
                        .arg(
                            Arg::new(ARG_JSON)
                                .long(ARG_JSON)
                                .action(ArgAction::SetTrue)
                                .help("Write the versioned binding health report"),
                        ),
                ),
        )
        .subcommand(
            Command::new(COMMAND_AUDIT)
                .about("Audit local locks, package hashes, cache integrity and permission roots")
                .arg(
                    Arg::new(ARG_JSON)
                        .long("json")
                        .action(ArgAction::SetTrue)
                        .help("Write the schema-v1 offline audit report to stdout"),
                )
                .arg(
                    Arg::new(ARG_STRICT)
                        .long("strict")
                        .action(ArgAction::SetTrue)
                        .help("Fail on any local finding or unsupported audit coverage"),
                ),
        )
        .subcommand(
            Command::new(COMMAND_DOC)
                .about("Generate deterministic public API documentation")
                .arg(
                    Arg::new(ARG_JSON)
                        .long("json")
                        .action(ArgAction::SetTrue)
                        .conflicts_with(ARG_FORMAT)
                        .help("Write the schema-v1 public API index to stdout"),
                )
                .arg(
                    Arg::new(ARG_FORMAT)
                        .long("format")
                        .value_name("FORMAT")
                        .value_parser(["markdown", "html", "json"])
                        .help("Render markdown, html or json"),
                )
                .arg(
                    Arg::new(ARG_OUTPUT)
                        .long("output")
                        .value_name("DIR")
                        .help("Write index and search files to a directory"),
                )
                .arg(
                    Arg::new(ARG_CHECK)
                        .long("check")
                        .action(ArgAction::SetTrue)
                        .conflicts_with_all([ARG_FORMAT, ARG_OUTPUT])
                        .help("Check public documentation coverage without writing files"),
                )
                .arg(
                    Arg::new(ARG_STRICT)
                        .long("strict")
                        .action(ArgAction::SetTrue)
                        .requires(ARG_CHECK)
                        .help("Fail the documentation check when public docs are missing"),
                ),
        )
        .subcommand(
            Command::new(COMMAND_SEARCH)
                .about("Search live CLI commands, checked public APIs, diagnostics and verified recipes")
                .arg(
                    Arg::new(ARG_QUERY)
                        .value_name("QUERY")
                        .required(true)
                        .allow_hyphen_values(true)
                        .value_parser(discovery::parse_query)
                        .help("Search terms or a recipe ID (at most 4096 UTF-8 bytes)"),
                )
                .arg(
                    Arg::new(ARG_JSON)
                        .long("json")
                        .action(ArgAction::SetTrue)
                        .help("Write the schema-v1 unified search report to stdout"),
                )
                .arg(
                    Arg::new(ARG_LIMIT)
                        .long("limit")
                        .value_name("N")
                        .default_value("10")
                        .value_parser(discovery::parse_limit)
                        .help("Return between 1 and 50 ranked results"),
                )
                .arg(
                    Arg::new(ARG_CURSOR)
                        .long("cursor")
                        .value_name("TOKEN")
                        .requires(ARG_JSON)
                        .help("Continue a JSON search page with its next_cursor token"),
                ),
        )
        .subcommand(
            Command::new(COMMAND_RECIPES)
                .about("Discover bundled, verified task recipes")
                .subcommand_required(true)
                .subcommand(
                    Command::new(COMMAND_SEARCH)
                        .about("Find relevant verified recipes without running them")
                        .arg(
                            Arg::new(ARG_QUERY)
                                .value_name("QUERY")
                                .required(true)
                                .allow_hyphen_values(true)
                                .value_parser(discovery::parse_query),
                        )
                        .arg(
                            Arg::new(ARG_LIMIT)
                                .long("limit")
                                .value_name("N")
                                .default_value("10")
                                .value_parser(discovery::parse_limit),
                        )
                        .arg(recipe_json_flag()),
                )
                .subcommand(
                    Command::new(COMMAND_SHOW)
                        .about("Show the recorded source, manifest and verification for a recipe")
                        .arg(Arg::new(ARG_RECIPE_ID).value_name("RECIPE_ID").required(true))
                        .arg(recipe_json_flag()),
                ),
        )
        .subcommand(
            Command::new(COMMAND_ASK)
                .about("Answer from verified local search evidence without executing a task")
                .arg(
                    Arg::new(ARG_QUERY)
                        .value_name("QUERY")
                        .required(true)
                        .allow_hyphen_values(true)
                        .value_parser(discovery::parse_query)
                        .help("Task, command, API or diagnostic terms (at most 4096 UTF-8 bytes)"),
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
        .subcommand(
            Command::new(COMMAND_SCHEMA)
                .about("Show the actual arguments, flags and side effects of a command")
                .arg(
                    Arg::new(ARG_COMMAND)
                        .value_name("COMMAND")
                        .required(true)
                        .num_args(1..)
                        .help("Command path, for example `check` or `cli search`"),
                )
                .arg(
                    Arg::new(ARG_JSON)
                        .long("json")
                        .action(ArgAction::SetTrue)
                        .help("Write schema-v1 JSON to stdout"),
                ),
        )
        .subcommand(
            Command::new(COMMAND_SKILLS)
                .about("Show or export the local agent workflow guide")
                .subcommand_required(true)
                .arg_required_else_help(true)
                .subcommand(Command::new(COMMAND_SHOW).about("Print the versioned agent workflow guide"))
                .subcommand(
                    Command::new(COMMAND_EXPORT)
                        .about("Export the versioned agent workflow guide")
                        .arg(
                            Arg::new(ARG_FORMAT)
                                .long(ARG_FORMAT)
                                .value_name("FORMAT")
                                .value_parser(["markdown"])
                                .required(true)
                                .help("Select the markdown guide format"),
                        )
                        .arg(
                            Arg::new(ARG_OUTPUT)
                                .long(ARG_OUTPUT)
                                .value_name("FILE")
                                .help("Write atomically to an explicit file instead of stdout"),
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
        .subcommand(
            Command::new(COMMAND_ADD)
                .about("Resolve and add a package dependency")
                .arg(
                    Arg::new(ARG_PACKAGE)
                        .required(true)
                        .value_name("NAME@VERSION")
                        .help("Package identity and exact or caret version"),
                ),
        )
        .subcommand(
            Command::new(COMMAND_REMOVE)
                .about("Remove a direct package dependency and update the lock")
                .arg(
                    Arg::new(ARG_PACKAGE)
                        .required(true)
                        .value_name("NAME|ALIAS")
                        .help("Direct dependency identity or alias"),
                ),
        )
        .subcommand(
            Command::new(COMMAND_UPDATE)
                .about("Resolve current manifest requirements and rewrite scatto.lock"),
        )
        .subcommand(
            Command::new(COMMAND_FETCH)
                .about("Verify and install every locked package from the local registry"),
        )
        .subcommand(
            Command::new(COMMAND_REWRITE)
                .about("Inventory source projects for a staged migration")
                .subcommand_required(true)
                .arg_required_else_help(true)
                .subcommand(
                    Command::new(COMMAND_SCAN)
                        .about("Create a bounded Go inventory and typed rewrite preview without source execution")
                        .arg(
                            Arg::new(ARG_SOURCE)
                                .required(true)
                                .value_name("SOURCE_DIR")
                                .help("Go module root to scan without executing its code"),
                        )
                        .arg(
                            Arg::new(ARG_FROM)
                                .long(ARG_FROM)
                                .value_name("LANGUAGE")
                                .value_parser(["go"])
                                .required(true)
                                .help("Source language importer to use (currently go)"),
                        )
                        .arg(
                            Arg::new(ARG_OUTPUT)
                                .long("out")
                                .value_name("NEW_DIR")
                                .required(true)
                                .help("New output directory outside the source tree"),
                        ),
                )
                .subcommand(
                    Command::new(COMMAND_PLAN)
                        .about("Show a verified read-only migration order from a Go inventory")
                        .arg(
                            Arg::new(ARG_SOURCE)
                                .required(true)
                                .value_name("MIGRATION_DIR")
                                .help("Directory containing manifest.json, inventory.json and migration-ir.json"),
                        )
                        .arg(
                            Arg::new(ARG_JSON)
                                .long("json")
                                .action(ArgAction::SetTrue)
                                .help("Write the versioned schema-v1 migration plan"),
                        ),
                )
                .subcommand(
                    Command::new(COMMAND_REPORT)
                        .about("Report package and symbol migration readiness without writing files")
                        .arg(Arg::new(ARG_SOURCE).required(true).value_name("MIGRATION_DIR")
                            .help("Directory containing manifest.json, inventory.json and migration-ir.json"))
                        .arg(Arg::new(ARG_JSON).long("json").action(ArgAction::SetTrue)
                            .help("Write the versioned schema-v1 migration report")),
                )
                .subcommand(
                    Command::new(COMMAND_CONVERT)
                        .about("Write deterministic preview candidates to a new Scatto library after checking the source snapshot")
                        .arg(
                            Arg::new(ARG_SOURCE)
                                .required(true)
                                .value_name("MIGRATION_DIR"),
                        )
                        .arg(
                            Arg::new(ARG_MODULE)
                                .long(ARG_MODULE)
                                .required(true)
                                .value_name("IMPORT_PATH"),
                        )
                        .arg(
                            Arg::new("source-root")
                                .long("source")
                                .required(true)
                                .value_name("GO_ROOT"),
                        )
                        .arg(
                            Arg::new(ARG_OUTPUT)
                                .long("out")
                                .required(true)
                                .value_name("NEW_DIR"),
                        )
                        .arg(
                            Arg::new(ARG_MODE)
                                .long(ARG_MODE)
                                .value_parser(["deterministic"])
                                .default_value("deterministic"),
                        )
                        .arg(
                            Arg::new(ARG_JSON)
                                .long("json")
                                .action(ArgAction::SetTrue)
                                .help("Write the conversion report as schema-v1 JSON"),
                        ),
                )
                .subcommand(
                    Command::new(COMMAND_VERIFY)
                        .about("Compare supported pure candidates on bounded fixtures")
                        .arg(Arg::new(ARG_SOURCE).required(true).value_name("MIGRATION_DIR"))
                        .arg(Arg::new(ARG_MODULE).long(ARG_MODULE).required(true).value_name("IMPORT_PATH"))
                        .arg(Arg::new("source-root").long("source").required(true).value_name("GO_ROOT"))
                        .arg(Arg::new(ARG_CONVERTED).long(ARG_CONVERTED).required(true).value_name("NEW_LIBRARY"))
                        .arg(Arg::new(ARG_FIXTURES).long(ARG_FIXTURES).value_name("JSON_FILE")
                            .help("Add typed, bounded cases from a schema-v1 fixture file"))
                        .arg(Arg::new(ARG_APPROVE_EXECUTION).long(ARG_APPROVE_EXECUTION).action(ArgAction::SetTrue)
                            .help("Explicitly approve running isolated generated candidate fixtures"))
                        .arg(Arg::new(ARG_OFFLINE).long(ARG_OFFLINE).action(ArgAction::SetTrue)
                            .help("Disable Go proxy, checksum and workspace resolution"))
                        .arg(Arg::new(ARG_JSON).long(ARG_JSON).action(ArgAction::SetTrue)
                            .help("Write the versioned schema-v1 fixture verification report")),
                ),
        )
        .subcommand(
            Command::new(COMMAND_CACHE)
                .about("Inspect and bound rebuildable build artifacts")
                .subcommand(
                    Command::new(COMMAND_STATS)
                        .about("Report cache size by category and the configured soft limit")
                        .arg(
                            Arg::new(ARG_JSON)
                                .long("json")
                                .action(ArgAction::SetTrue)
                                .help("Write schema-v1 JSON to stdout"),
                        ),
                )
                .subcommand(
                    Command::new(COMMAND_LIMIT)
                        .about("Set the rebuildable artifact cache soft limit")
                        .arg(
                            Arg::new(ARG_BYTES)
                                .required(true)
                                .value_name("BYTES")
                                .help("Decimal bytes or a B/KiB/MiB/GiB suffix"),
                        ),
                )
                .subcommand(
                    Command::new(COMMAND_PRUNE)
                        .about("Evict least-recently-used cache entries to the soft limit")
                        .arg(
                            Arg::new(ARG_DRY_RUN)
                                .long("dry-run")
                                .action(ArgAction::SetTrue)
                                .help("Report reclaimable bytes without deleting entries"),
                        ),
                ),
        )
}

fn offline_flag() -> Arg {
    Arg::new(ARG_OFFLINE)
        .long("offline")
        .action(ArgAction::SetTrue)
        .help("Confirm no network or implicit registry access")
}

fn locked_flag() -> Arg {
    Arg::new(ARG_LOCKED)
        .long("locked")
        .action(ArgAction::SetTrue)
        .help("Refuse any lock file modification")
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
        Some((COMMAND_CHECK, matches)) => run_check(matches, stdout, stderr),
        Some((COMMAND_EXPLAIN, matches)) => explain::run(
            matches.get_one::<String>(ARG_CODE).map(String::as_str),
            matches.get_flag(ARG_JSON),
            stdout,
            stderr,
        ),
        Some((COMMAND_INSPECT_HOLE, matches)) => run_inspect_hole(matches, stdout, stderr),
        Some((COMMAND_CONTEXT, matches)) => run_context(matches, stdout, stderr),
        Some((COMMAND_INSPECT, matches)) => run_inspect(matches, stdout, stderr),
        Some((COMMAND_REFERENCES, matches)) => run_references(matches, stdout, stderr),
        Some((COMMAND_IMPACT, matches)) => run_impact(matches, stdout, stderr),
        Some((COMMAND_MCP, _)) => run_mcp(stderr),
        Some((COMMAND_CONTRACT, matches)) => run_contract(matches, stdout, stderr),
        Some((COMMAND_ADAPTER, matches)) => match matches.subcommand() {
            Some((COMMAND_VALIDATE, matches)) => adapter::validate(
                adapter::ValidationOptions {
                    manifest: matches.get_one::<String>(ARG_MANIFEST).map(Path::new),
                    package_root: matches.get_one::<String>(ARG_PACKAGE_ROOT).map(Path::new),
                    target: matches.get_one::<String>(ARG_TARGET).map(String::as_str),
                    bridge_abi: matches.get_one::<u32>(ARG_BRIDGE_ABI).copied(),
                    require_probe: matches.get_flag(ARG_REQUIRE_PROBE),
                    json: matches.get_flag(ARG_JSON),
                },
                stdout,
                stderr,
            ),
            Some((COMMAND_PIN, matches)) => {
                let Some(project) = open_project(stderr)? else {
                    return Ok(EXIT_USAGE);
                };
                adapter::pin(
                    project.root(),
                    matches.get_one::<String>(ARG_PACKAGE).map(String::as_str),
                    matches.get_one::<String>(ARG_MANIFEST).map(String::as_str),
                    matches.get_one::<String>(ARG_TARGET).map(String::as_str),
                    matches.get_one::<u32>(ARG_BRIDGE_ABI).copied(),
                    stdout,
                    stderr,
                )
            }
            Some((COMMAND_UNPIN, matches)) => {
                let Some(project) = open_project(stderr)? else {
                    return Ok(EXIT_USAGE);
                };
                adapter::unpin(
                    project.root(),
                    matches.get_one::<String>(ARG_PACKAGE).map(String::as_str),
                    stdout,
                    stderr,
                )
            }
            Some((COMMAND_EXPORT_REGISTRY, matches)) => {
                let Some(project) = open_project(stderr)? else {
                    return Ok(EXIT_USAGE);
                };
                let Some(output) = matches.get_one::<PathBuf>(ARG_OUTPUT) else {
                    return Ok(EXIT_USAGE);
                };
                adapter::export_registry(&project, output, stdout, stderr)
            }
            _ => {
                command().write_help(stderr)?;
                Ok(EXIT_USAGE)
            }
        },
        Some((COMMAND_BIND, matches)) => match matches.subcommand() {
            Some(("bridge", matches)) => bridge::run(matches, stdout, stderr),
            Some((COMMAND_INSPECT, matches)) => {
                bind::analyze_header(matches, None, matches.get_flag(ARG_JSON), stdout)
            }
            Some((COMMAND_PLAN, matches)) => {
                let Some(policy) = matches.get_one::<PathBuf>(ARG_POLICY) else {
                    return Ok(EXIT_USAGE);
                };
                bind::analyze_header(matches, Some(policy), true, stdout)
            }
            Some((COMMAND_GENERATE, matches)) => bind::bundle(
                matches,
                scatto_build::CBindingBundleAction::Generate,
                ARG_OUTPUT,
                stdout,
            ),
            Some((COMMAND_VERIFY, matches)) => bind::bundle(
                matches,
                scatto_build::CBindingBundleAction::Verify,
                ARG_GENERATED,
                stdout,
            ),
            Some((COMMAND_DOCTOR, matches)) => {
                let Some(project) = open_project(stderr)? else {
                    return Ok(EXIT_USAGE);
                };
                bind::doctor(
                    &project,
                    matches.get_flag(ARG_JSON),
                    matches.get_flag(ARG_REQUIRE_PROBE),
                    stdout,
                )
            }
            _ => Ok(EXIT_USAGE),
        },
        Some((COMMAND_FIX, matches)) => run_fix(matches, stdout, stderr),
        Some((COMMAND_TEST_PLAN, matches)) => run_test_plan(matches, stdout, stderr),
        Some((COMMAND_BUILD, matches)) => run_build(matches.get_flag(ARG_RELEASE), stdout, stderr),
        Some((COMMAND_RUN, matches)) => run_program(matches, stdout, stderr),
        Some((COMMAND_FMT, matches)) => run_format(
            matches.get_flag(ARG_CHECK),
            matches.get_one::<String>(ARG_ENGINE).map(String::as_str),
            stdout,
            stderr,
        ),
        Some((COMMAND_TEST, matches)) => run_tests(matches, stdout, stderr),
        Some((COMMAND_DOCTOR, matches)) => doctor::run(
            matches.get_flag(ARG_JSON),
            matches.get_flag(ARG_VERBOSE),
            stdout,
        ),
        Some((COMMAND_AUDIT, matches)) => {
            let Some(project) = open_project(stderr)? else {
                return Ok(EXIT_USAGE);
            };
            audit::run(
                project.root(),
                project.manifest(),
                matches.get_flag(ARG_STRICT),
                matches.get_flag(ARG_JSON),
                stdout,
            )
        }
        Some((COMMAND_DOC, matches)) => {
            let Some(project) = open_project(stderr)? else {
                return Ok(EXIT_USAGE);
            };
            if matches.get_flag(ARG_CHECK) {
                return doc::check(
                    &project,
                    matches.get_flag(ARG_JSON),
                    matches.get_flag(ARG_STRICT),
                    stdout,
                    stderr,
                );
            }
            let format = if matches.get_flag(ARG_JSON) {
                doc::Format::Json
            } else if let Some(value) = matches.get_one::<String>(ARG_FORMAT) {
                match doc::Format::parse(value) {
                    Some(format) => format,
                    None => {
                        writeln!(stderr, "scatto: unsupported documentation format `{value}`")?;
                        return Ok(EXIT_USAGE);
                    }
                }
            } else {
                doc::Format::Markdown
            };
            let output = matches.get_one::<String>(ARG_OUTPUT).map(PathBuf::from);
            doc::run(&project, format, output.as_deref(), stdout, stderr)
        }
        Some((COMMAND_SEARCH, matches)) => search::run(
            matches.get_one::<String>(ARG_QUERY).map(String::as_str),
            matches.get_flag(ARG_JSON),
            matches.get_one::<u8>(ARG_LIMIT).copied().unwrap_or(10),
            matches.get_one::<String>(ARG_CURSOR).map(String::as_str),
            stdout,
            stderr,
        ),
        Some((COMMAND_RECIPES, matches)) => match matches.subcommand() {
            Some((COMMAND_SEARCH, args)) => recipes::run(
                recipes::Request::Search {
                    query: args.get_one::<String>(ARG_QUERY).map_or("", String::as_str),
                    limit: args.get_one::<u8>(ARG_LIMIT).copied().unwrap_or(10),
                },
                args.get_flag(ARG_JSON),
                stdout,
                stderr,
            ),
            Some((COMMAND_SHOW, args)) => recipes::run(
                recipes::Request::Show {
                    id: args
                        .get_one::<String>(ARG_RECIPE_ID)
                        .map_or("", String::as_str),
                },
                args.get_flag(ARG_JSON),
                stdout,
                stderr,
            ),
            _ => Ok(EXIT_USAGE),
        },
        Some((COMMAND_ASK, matches)) => search::ask(
            matches.get_one::<String>(ARG_QUERY).map(String::as_str),
            stdout,
            stderr,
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
        Some((COMMAND_SCHEMA, matches)) => {
            let command = matches
                .get_many::<String>(ARG_COMMAND)
                .map(|values| values.cloned().collect::<Vec<_>>())
                .unwrap_or_default();
            discovery::schema(&command, matches.get_flag(ARG_JSON), stdout, stderr)
        }
        Some((COMMAND_SKILLS, matches)) => match matches.subcommand() {
            Some((COMMAND_SHOW, _)) => skills::show(stdout),
            Some((COMMAND_EXPORT, matches)) => {
                let output = matches.get_one::<String>(ARG_OUTPUT).map(PathBuf::from);
                skills::export(output.as_deref(), stdout, stderr)
            }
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
        Some((COMMAND_ADD, matches)) => run_add(matches, stdout, stderr),
        Some((COMMAND_REMOVE, matches)) => run_remove(matches, stdout, stderr),
        Some((COMMAND_UPDATE, _)) => run_update(stdout, stderr),
        Some((COMMAND_FETCH, _)) => run_fetch(stdout, stderr),
        Some((COMMAND_REWRITE, matches)) => match matches.subcommand() {
            Some((COMMAND_SCAN, matches)) => rewrite::scan(
                matches.get_one::<String>(ARG_SOURCE).map(String::as_str),
                matches.get_one::<String>(ARG_FROM).map(String::as_str),
                matches.get_one::<String>(ARG_OUTPUT).map(String::as_str),
                stdout,
                stderr,
            ),
            Some((COMMAND_PLAN, matches)) => rewrite::plan(
                matches.get_one::<String>(ARG_SOURCE).map(String::as_str),
                matches.get_flag(ARG_JSON),
                stdout,
                stderr,
            ),
            Some((COMMAND_REPORT, matches)) => rewrite::report(
                matches.get_one::<String>(ARG_SOURCE).map(String::as_str),
                matches.get_flag(ARG_JSON),
                stdout,
                stderr,
            ),
            Some((COMMAND_CONVERT, matches)) => rewrite::convert(
                rewrite::ConvertOptions {
                    migration_directory: matches.get_one::<String>(ARG_SOURCE).map(String::as_str),
                    module: matches.get_one::<String>(ARG_MODULE).map(String::as_str),
                    source_root: matches.get_one::<String>("source-root").map(String::as_str),
                    output_directory: matches.get_one::<String>(ARG_OUTPUT).map(String::as_str),
                    mode: matches.get_one::<String>(ARG_MODE).map(String::as_str),
                    json_output: matches.get_flag(ARG_JSON),
                },
                stdout,
                stderr,
            ),
            Some((COMMAND_VERIFY, matches)) => rewrite::verify(
                rewrite::VerifyOptions {
                    migration_directory: matches.get_one::<String>(ARG_SOURCE).map(String::as_str),
                    module: matches.get_one::<String>(ARG_MODULE).map(String::as_str),
                    source_root: matches.get_one::<String>("source-root").map(String::as_str),
                    converted_directory: matches
                        .get_one::<String>(ARG_CONVERTED)
                        .map(String::as_str),
                    fixtures_file: matches.get_one::<String>(ARG_FIXTURES).map(String::as_str),
                    approve_execution: matches.get_flag(ARG_APPROVE_EXECUTION),
                    offline: matches.get_flag(ARG_OFFLINE),
                    json_output: matches.get_flag(ARG_JSON),
                },
                stdout,
                stderr,
            ),
            _ => {
                command().write_help(stderr)?;
                Ok(EXIT_USAGE)
            }
        },
        Some((COMMAND_CACHE, matches)) => run_cache(matches, stdout, stderr),
        _ => {
            command().write_help(stderr)?;
            Ok(EXIT_USAGE)
        }
    }
}

fn resolver_environment() -> io::Result<ResolverEnvironment> {
    let parse = |value: &'static str, label: &'static str| {
        semver::Version::parse(value).map_err(|error| {
            io::Error::other(format!("invalid {label} version `{value}`: {error}"))
        })
    };
    Ok(ResolverEnvironment {
        compiler: parse(COMPILER_VERSION, "compiler")?,
        std: parse(STD_VERSION, "standard library")?,
    })
}

fn run_add(
    matches: &clap::ArgMatches,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let Some(value) = matches.get_one::<String>(ARG_PACKAGE) else {
        writeln!(stderr, "scatto: package argument is required")?;
        return Ok(EXIT_USAGE);
    };
    let dependency = match parse_add_argument(value) {
        Ok(dependency) => dependency,
        Err(error) => return write_package_error(&error, stderr),
    };
    let Some(project) = open_project(stderr)? else {
        return Ok(EXIT_USAGE);
    };
    let environment = resolver_environment()?;
    match add_dependency(project.root(), dependency, &environment) {
        Ok(lock) => {
            writeln!(
                stdout,
                "locked {} package{}",
                lock.packages().len(),
                if lock.packages().len() == 1 { "" } else { "s" }
            )?;
            Ok(0)
        }
        Err(error) => write_package_error(&error, stderr),
    }
}

fn run_remove(
    matches: &clap::ArgMatches,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let Some(value) = matches.get_one::<String>(ARG_PACKAGE) else {
        writeln!(stderr, "scatto: package argument is required")?;
        return Ok(EXIT_USAGE);
    };
    let Some(project) = open_project(stderr)? else {
        return Ok(EXIT_USAGE);
    };
    let environment = resolver_environment()?;
    match remove_dependency(project.root(), value, &environment) {
        Ok(lock) => {
            writeln!(
                stdout,
                "locked {} package{}",
                lock.packages().len(),
                if lock.packages().len() == 1 { "" } else { "s" }
            )?;
            Ok(0)
        }
        Err(error) => write_package_error(&error, stderr),
    }
}

fn run_update(stdout: &mut impl Write, stderr: &mut impl Write) -> io::Result<u8> {
    let Some(project) = open_project(stderr)? else {
        return Ok(EXIT_USAGE);
    };
    let environment = resolver_environment()?;
    match update_dependencies(project.root(), &environment) {
        Ok(lock) => {
            writeln!(
                stdout,
                "locked {} package{}",
                lock.packages().len(),
                if lock.packages().len() == 1 { "" } else { "s" }
            )?;
            Ok(0)
        }
        Err(error) => write_package_error(&error, stderr),
    }
}

fn run_fetch(stdout: &mut impl Write, stderr: &mut impl Write) -> io::Result<u8> {
    let Some(project) = open_project(stderr)? else {
        return Ok(EXIT_USAGE);
    };
    match fetch_dependencies(project.root()) {
        Ok(count) => {
            writeln!(
                stdout,
                "fetched {count} package{}",
                if count == 1 { "" } else { "s" }
            )?;
            Ok(0)
        }
        Err(error) => write_package_error(&error, stderr),
    }
}

fn write_package_error(
    error: &scatto_package::PackageError,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    writeln!(stderr, "scatto: {error}")?;
    Ok(error.exit_code())
}

fn run_cache(
    matches: &clap::ArgMatches,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let cache = match scatto_cache::Cache::open(scatto_build::default_cache_root()) {
        Ok(cache) => cache,
        Err(error) => {
            writeln!(stderr, "scatto: build cache failed: {error}")?;
            return Ok(EXIT_INTERNAL);
        }
    };
    match matches.subcommand() {
        Some((COMMAND_STATS, matches)) => {
            let stats = match cache.stats() {
                Ok(stats) => stats,
                Err(error) => {
                    writeln!(stderr, "scatto: build cache failed: {error}")?;
                    return Ok(EXIT_INTERNAL);
                }
            };
            if matches.get_flag(ARG_JSON) {
                let categories = stats
                    .categories
                    .iter()
                    .map(|(name, bytes)| (name.clone(), serde_json::json!(bytes)))
                    .collect::<serde_json::Map<_, _>>();
                let value = serde_json::json!({
                    "schema": 1,
                    "limit_bytes": stats.limit_bytes,
                    "total_bytes": stats.total_bytes,
                    "over_limit": stats.over_limit(),
                    "entry_count": stats.entry_count,
                    "categories": categories,
                });
                writeln!(stdout, "{value}")?;
            } else {
                writeln!(
                    stdout,
                    "cache: {} of {} (soft limit{})",
                    format_bytes(stats.total_bytes),
                    format_bytes(stats.limit_bytes),
                    if stats.over_limit() {
                        ", over limit"
                    } else {
                        ""
                    }
                )?;
                for (name, bytes) in stats.categories {
                    writeln!(stdout, "  {name}: {}", format_bytes(bytes))?;
                }
            }
            Ok(0)
        }
        Some((COMMAND_LIMIT, matches)) => {
            let Some(value) = matches.get_one::<String>(ARG_BYTES) else {
                writeln!(stderr, "scatto: cache limit value is required")?;
                return Ok(EXIT_USAGE);
            };
            let limit = match parse_size(value) {
                Ok(limit) => limit,
                Err(message) => {
                    writeln!(stderr, "scatto: {message}")?;
                    return Ok(EXIT_USAGE);
                }
            };
            match cache.set_limit_bytes(limit) {
                Ok(()) => {
                    writeln!(stdout, "cache limit: {}", format_bytes(limit))?;
                    Ok(0)
                }
                Err(error) => {
                    writeln!(stderr, "scatto: build cache failed: {error}")?;
                    Ok(EXIT_INTERNAL)
                }
            }
        }
        Some((COMMAND_PRUNE, matches)) => {
            let dry_run = matches.get_flag(ARG_DRY_RUN);
            match cache.prune(dry_run) {
                Ok(report) => {
                    let action = if dry_run {
                        "would reclaim"
                    } else {
                        "reclaimed"
                    };
                    writeln!(
                        stdout,
                        "cache prune: {action} {} from {} entr{}",
                        format_bytes(report.reclaimed_bytes),
                        report.removed_entries,
                        if report.removed_entries == 1 {
                            "y"
                        } else {
                            "ies"
                        }
                    )?;
                    if report.skipped_locked > 0 {
                        writeln!(
                            stdout,
                            "  skipped {} active entr{}",
                            report.skipped_locked,
                            if report.skipped_locked == 1 {
                                "y"
                            } else {
                                "ies"
                            }
                        )?;
                    }
                    if report.over_limit {
                        writeln!(
                            stdout,
                            "  cache remains over the soft limit at {}",
                            format_bytes(report.after_bytes)
                        )?;
                    }
                    Ok(0)
                }
                Err(error) => {
                    writeln!(stderr, "scatto: build cache failed: {error}")?;
                    Ok(EXIT_INTERNAL)
                }
            }
        }
        _ => {
            command().write_help(stderr)?;
            Ok(EXIT_USAGE)
        }
    }
}

fn parse_size(value: &str) -> Result<u64, String> {
    let value = value.trim();
    let split = value
        .find(|character: char| !character.is_ascii_digit())
        .unwrap_or(value.len());
    let (digits, suffix) = value.split_at(split);
    if digits.is_empty() {
        return Err(format!("invalid cache size `{value}`"));
    }
    let amount = digits
        .parse::<u64>()
        .map_err(|_| format!("invalid cache size `{value}`"))?;
    let multiplier = match suffix.trim() {
        "B" | "" => 1,
        "KiB" => 1024,
        "MiB" => 1024 * 1024,
        "GiB" => 1024 * 1024 * 1024,
        _ => return Err(format!("invalid cache size unit in `{value}`")),
    };
    amount
        .checked_mul(multiplier)
        .ok_or_else(|| format!("cache size `{value}` is too large"))
}

fn format_bytes(bytes: u64) -> String {
    const UNITS: [(&str, u64); 4] = [
        ("GiB", 1024 * 1024 * 1024),
        ("MiB", 1024 * 1024),
        ("KiB", 1024),
        ("B", 1),
    ];
    for (unit, size) in UNITS {
        if bytes >= size {
            if size == 1 {
                return format!("{bytes} B");
            }
            return format!("{:.1} {unit}", bytes as f64 / size as f64);
        }
    }
    "0 B".to_owned()
}

fn run_contract(
    matches: &clap::ArgMatches,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let read = |path: &str| -> io::Result<Vec<u8>> {
        let file = fs::File::open(path)
            .map_err(|error| io::Error::new(error.kind(), format!("{path}: {error}")))?;
        let mut bytes = Vec::new();
        file.take(MAX_DOCUMENT_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| io::Error::new(error.kind(), format!("{path}: {error}")))?;
        Ok(bytes)
    };
    let mut validate = |bytes: &[u8]| -> io::Result<Result<_, u8>> {
        match parse_and_validate(bytes) {
            Ok(contract) => Ok(Ok(contract)),
            Err(diagnostics) => {
                let report = serde_json::to_string(&ValidationReport::new(&diagnostics)).map_err(
                    |error| io::Error::other(format!("cannot serialize report: {error}")),
                )?;
                writeln!(stdout, "{report}")?;
                Ok(Err(EXIT_DIAGNOSTIC))
            }
        }
    };
    let Some((action, args)) = matches.subcommand() else {
        return Ok(EXIT_USAGE);
    };
    let source = if action == "diff" {
        None
    } else {
        args.get_one::<String>(ARG_SOURCE).map(String::as_str)
    };
    let Some(source) = source else {
        if action != "diff" {
            return Ok(EXIT_USAGE);
        }
        let Some(old_path) = args.get_one::<String>(ARG_OLD_CONTRACT).map(String::as_str) else {
            return Ok(EXIT_USAGE);
        };
        let Some(new_path) = args.get_one::<String>(ARG_NEW_CONTRACT).map(String::as_str) else {
            return Ok(EXIT_USAGE);
        };
        let old_bytes = match read(old_path) {
            Ok(bytes) => bytes,
            Err(error) => {
                writeln!(stderr, "scatto: cannot read old contract: {error}")?;
                return Ok(EXIT_USAGE);
            }
        };
        let new_bytes = match read(new_path) {
            Ok(bytes) => bytes,
            Err(error) => {
                writeln!(stderr, "scatto: cannot read new contract: {error}")?;
                return Ok(EXIT_USAGE);
            }
        };
        let old = match validate(&old_bytes)? {
            Ok(value) => value,
            Err(code) => return Ok(code),
        };
        let new = match validate(&new_bytes)? {
            Ok(value) => value,
            Err(code) => return Ok(code),
        };
        let report = contract_diff(&old, &new);
        let failed = args.get_flag(ARG_STRICT) && !report.passes_strict();
        writeln!(
            stdout,
            "{}",
            serde_json::to_string(&report).map_err(|error| io::Error::other(error.to_string()))?
        )?;
        return Ok(if failed { EXIT_DIAGNOSTIC } else { 0 });
    };
    let bytes = match read(source) {
        Ok(bytes) => bytes,
        Err(error) => {
            writeln!(stderr, "scatto: cannot read contract: {error}")?;
            return Ok(EXIT_USAGE);
        }
    };
    let contract = match validate(&bytes)? {
        Ok(value) => value,
        Err(code) => return Ok(code),
    };
    match action {
        "validate" => writeln!(
            stdout,
            "{{\"schema_version\":1,\"success\":true,\"diagnostics\":[]}}"
        )?,
        "hash" => writeln!(stdout, "{}", contract_hash(&contract))?,
        "openapi" => {
            let path = args
                .get_one::<String>(ARG_OUTPUT)
                .expect("required by clap");
            if let Err(error) = publish_openapi(path.as_ref(), &contract) {
                writeln!(stderr, "scatto: cannot publish OpenAPI artifact: {error}")?;
                return Ok(EXIT_USAGE);
            }
        }
        "sdk" => {
            let path = args
                .get_one::<String>(ARG_OUTPUT)
                .expect("required by clap");
            let bundle = emit_typescript_bundle(&contract);
            if let Err(error) = publish_typescript(path.as_ref(), &bundle) {
                writeln!(stderr, "scatto: cannot publish TypeScript SDK: {error}")?;
                return Ok(EXIT_USAGE);
            }
        }
        "check-sdk" => {
            let path = args
                .get_one::<String>(ARG_OUTPUT)
                .expect("required by clap");
            let bundle = emit_typescript_bundle(&contract);
            let state = match inspect_typescript(path.as_ref(), &bundle) {
                Ok(state) => state,
                Err(error) => {
                    writeln!(stderr, "scatto: cannot inspect TypeScript SDK: {error}")?;
                    return Ok(EXIT_USAGE);
                }
            };
            let label = match state {
                SdkOutputState::Missing => "missing",
                SdkOutputState::Fresh => "fresh",
                SdkOutputState::Stale => "stale",
                SdkOutputState::UnownedOrModified => "unowned_or_modified",
            };
            writeln!(stdout, "{{\"schema_version\":1,\"state\":\"{label}\"}}")?;
            return Ok(if state == SdkOutputState::Fresh {
                0
            } else {
                EXIT_DIAGNOSTIC
            });
        }
        _ => {
            return Ok(EXIT_USAGE);
        }
    }
    Ok(0)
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

fn run_check(
    matches: &clap::ArgMatches,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let Some(project) = open_project(stderr)? else {
        return Ok(EXIT_USAGE);
    };
    let checked = match project.check() {
        Ok(checked) => checked,
        Err(error) => return write_project_error(&error, stderr),
    };
    if matches.get_flag(ARG_JSON) {
        let schema_version = matches
            .get_one::<String>(ARG_SCHEMA_VERSION)
            .map(String::as_str)
            .unwrap_or("1");
        let value = match schema_version {
            "1" => checked.report().to_json().map_err(|error| {
                io::Error::other(format!("cannot serialize diagnostics: {error}"))
            })?,
            "2" => semantic::check_v2_json(&checked).map_err(|error| {
                io::Error::other(format!("cannot serialize diagnostics: {error}"))
            })?,
            value => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("unsupported diagnostic schema version `{value}`"),
                ));
            }
        };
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

fn run_inspect_hole(
    matches: &clap::ArgMatches,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let Some(project) = open_project(stderr)? else {
        return Ok(EXIT_USAGE);
    };
    let checked = match project.check_read_only() {
        Ok(checked) => checked,
        Err(error) => return write_project_error(&error, stderr),
    };
    let Some(public_id) = matches.get_one::<String>(ARG_HOLE) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "inspect-hole requires a public hole ID",
        ));
    };
    let limit = matches
        .get_one::<usize>(ARG_LIMIT)
        .copied()
        .unwrap_or(semantic::MAX_SEMANTIC_ITEMS);
    match semantic::inspect_hole_json(
        &checked,
        public_id,
        matches.get_one::<String>(ARG_REVISION).map(String::as_str),
        matches.get_one::<String>(ARG_PAGE).map(String::as_str),
        limit,
    ) {
        Ok(value) => {
            writeln!(stdout, "{value}")?;
            Ok(0)
        }
        Err(message) => {
            writeln!(stderr, "scatto: {message}")?;
            Ok(EXIT_DIAGNOSTIC)
        }
    }
}

fn run_context(
    matches: &clap::ArgMatches,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let Some(project) = open_project(stderr)? else {
        return Ok(EXIT_USAGE);
    };
    let report = match semantic_context(&project) {
        Ok(report) => report,
        Err(error) => {
            writeln!(stderr, "scatto: {error}")?;
            return Ok(EXIT_DIAGNOSTIC);
        }
    };
    let limit = matches
        .get_one::<usize>(ARG_LIMIT)
        .copied()
        .unwrap_or(semantic::MAX_SEMANTIC_ITEMS);
    finish_semantic_json(
        semantic::context_json(
            report,
            matches.get_flag(ARG_COMPACT),
            matches.get_one::<String>(ARG_REVISION).map(String::as_str),
            matches.get_one::<String>(ARG_PAGE).map(String::as_str),
            limit,
        ),
        stdout,
        stderr,
    )
}

fn run_inspect(
    matches: &clap::ArgMatches,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let Some(project) = open_project(stderr)? else {
        return Ok(EXIT_USAGE);
    };
    let Some(symbol) = matches.get_one::<String>(ARG_SYMBOL) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "inspect requires a symbol",
        ));
    };
    let report = match semantic_inspect(&project, symbol) {
        Ok(report) => report,
        Err(error) => {
            writeln!(stderr, "scatto: {error}")?;
            return Ok(EXIT_DIAGNOSTIC);
        }
    };
    let limit = matches
        .get_one::<usize>(ARG_LIMIT)
        .copied()
        .unwrap_or(semantic::MAX_SEMANTIC_ITEMS);
    finish_semantic_json(
        semantic::inspect_json(
            report,
            matches.get_one::<String>(ARG_REVISION).map(String::as_str),
            matches.get_one::<String>(ARG_PAGE).map(String::as_str),
            limit,
        ),
        stdout,
        stderr,
    )
}

fn run_references(
    matches: &clap::ArgMatches,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let Some(project) = open_project(stderr)? else {
        return Ok(EXIT_USAGE);
    };
    let Some(symbol) = matches.get_one::<String>(ARG_SYMBOL) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "references requires a symbol",
        ));
    };
    let report = match semantic_references(&project, symbol) {
        Ok(report) => report,
        Err(error) => {
            writeln!(stderr, "scatto: {error}")?;
            return Ok(EXIT_DIAGNOSTIC);
        }
    };
    let limit = matches
        .get_one::<usize>(ARG_LIMIT)
        .copied()
        .unwrap_or(semantic::MAX_SEMANTIC_ITEMS);
    finish_semantic_json(
        semantic::references_json(
            report,
            matches.get_one::<String>(ARG_REVISION).map(String::as_str),
            matches.get_one::<String>(ARG_PAGE).map(String::as_str),
            limit,
        ),
        stdout,
        stderr,
    )
}

fn run_impact(
    matches: &clap::ArgMatches,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let Some(project) = open_project(stderr)? else {
        return Ok(EXIT_USAGE);
    };
    let Some(symbol) = matches.get_one::<String>(ARG_SYMBOL) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "impact requires a symbol",
        ));
    };
    let report = match semantic_impact(&project, symbol) {
        Ok(report) => report,
        Err(error) => {
            writeln!(stderr, "scatto: {error}")?;
            return Ok(EXIT_DIAGNOSTIC);
        }
    };
    let limit = matches
        .get_one::<usize>(ARG_LIMIT)
        .copied()
        .unwrap_or(semantic::MAX_SEMANTIC_ITEMS);
    finish_semantic_json(
        semantic::impact_json(
            report,
            matches.get_one::<String>(ARG_REVISION).map(String::as_str),
            matches.get_one::<String>(ARG_PAGE).map(String::as_str),
            limit,
        ),
        stdout,
        stderr,
    )
}

fn finish_semantic_json(
    result: Result<String, String>,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    match result {
        Ok(value) => {
            writeln!(stdout, "{value}")?;
            Ok(0)
        }
        Err(message) => {
            writeln!(stderr, "scatto: {message}")?;
            Ok(EXIT_DIAGNOSTIC)
        }
    }
}

fn run_mcp(stderr: &mut impl Write) -> io::Result<u8> {
    match mcp::run_stdio() {
        Ok(()) => Ok(0),
        Err(error) => {
            writeln!(stderr, "scatto mcp: {error}")?;
            Ok(EXIT_INTERNAL)
        }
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
                "scatto: unknown permission `{value}`; expected network, network_listen, filesystem_read, filesystem_write, env or process"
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
    engine: Option<&str>,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let Some(project) = open_project(stderr)? else {
        return Ok(EXIT_USAGE);
    };
    let renderer = if engine == Some("rust") {
        None
    } else {
        let path = env::current_exe()?.with_file_name("scatto-fmt");
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() => Some(path),
            Err(error) if error.kind() == io::ErrorKind::NotFound && engine.is_none() => None,
            _ => {
                writeln!(
                    stderr,
                    "scatto: expected a regular renderer at {} (use --engine rust for the built-in formatter)",
                    path.display()
                )?;
                return Ok(EXIT_INTERNAL);
            }
        }
    };
    let selected = match renderer.as_deref() {
        Some(path) if engine.is_some() => FormatEngine::Scatto(path),
        Some(path) => FormatEngine::Auto(path),
        None => FormatEngine::Rust,
    };
    match project.format_with_engine(check_only, selected) {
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

fn run_fix(
    matches: &clap::ArgMatches,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let Some(project) = open_project(stderr)? else {
        return Ok(EXIT_USAGE);
    };
    let report = match propose_fix(&project) {
        Ok(report) => report,
        Err(error) => {
            writeln!(stderr, "scatto: {error}")?;
            return Ok(EXIT_DIAGNOSTIC);
        }
    };
    if let Some(expected) = matches.get_one::<String>(ARG_REVISION)
        && expected != &report.revision
    {
        writeln!(
            stderr,
            "scatto: stale revision: expected {expected}, current {}",
            report.revision
        )?;
        return Ok(EXIT_DIAGNOSTIC);
    }
    let json = serde_json::to_string(&report)
        .map_err(|error| io::Error::other(format!("cannot serialize proposed fixes: {error}")))?;
    if json.len() > semantic::MAX_SEMANTIC_BYTES {
        writeln!(
            stderr,
            "scatto: proposed fix report exceeds the {}-byte response limit",
            semantic::MAX_SEMANTIC_BYTES
        )?;
        return Ok(EXIT_DIAGNOSTIC);
    }
    writeln!(stdout, "{json}")?;
    Ok(0)
}

fn run_test_plan(
    matches: &clap::ArgMatches,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let Some(project) = open_project(stderr)? else {
        return Ok(EXIT_USAGE);
    };
    let changed = changed_paths(matches);
    let report = match test_plan(&project, &changed) {
        Ok(report) => report,
        Err(error) => {
            writeln!(stderr, "scatto: {error}")?;
            return Ok(EXIT_DIAGNOSTIC);
        }
    };
    if let Some(expected) = matches.get_one::<String>(ARG_REVISION)
        && expected != &report.revision
    {
        writeln!(
            stderr,
            "scatto: stale revision: expected {expected}, current {}",
            report.revision
        )?;
        return Ok(EXIT_DIAGNOSTIC);
    }
    let json = serde_json::to_string(&report)
        .map_err(|error| io::Error::other(format!("cannot serialize test plan: {error}")))?;
    if json.len() > semantic::MAX_SEMANTIC_BYTES {
        writeln!(
            stderr,
            "scatto: test plan exceeds the {}-byte response limit",
            semantic::MAX_SEMANTIC_BYTES
        )?;
        return Ok(EXIT_DIAGNOSTIC);
    }
    writeln!(stdout, "{json}")?;
    Ok(0)
}

fn changed_paths(matches: &clap::ArgMatches) -> Vec<String> {
    matches
        .get_many::<String>(ARG_CHANGED)
        .into_iter()
        .flatten()
        .cloned()
        .collect()
}

fn run_tests(
    matches: &clap::ArgMatches,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let Some(project) = open_project(stderr)? else {
        return Ok(EXIT_USAGE);
    };
    if matches.get_flag(ARG_JSON) {
        let changed = changed_paths(matches);
        let report = match test_plan(&project, &changed) {
            Ok(report) => report,
            Err(error) => {
                writeln!(stderr, "scatto: {error}")?;
                return Ok(EXIT_DIAGNOSTIC);
            }
        };
        let json = serde_json::to_string(&report)
            .map_err(|error| io::Error::other(format!("cannot serialize test plan: {error}")))?;
        if json.len() > semantic::MAX_SEMANTIC_BYTES {
            writeln!(
                stderr,
                "scatto: test plan exceeds the {}-byte response limit",
                semantic::MAX_SEMANTIC_BYTES
            )?;
            return Ok(EXIT_DIAGNOSTIC);
        }
        writeln!(stdout, "{json}")?;
        return Ok(0);
    }
    let selected = if matches.get_flag(ARG_AFFECTED) {
        let changed = changed_paths(matches);
        let plan = match test_plan(&project, &changed) {
            Ok(plan) => plan,
            Err(error) => {
                writeln!(stderr, "scatto: {error}")?;
                return Ok(EXIT_DIAGNOSTIC);
            }
        };
        if matches.get_flag(ARG_PLAN) {
            for test in &plan.tests {
                writeln!(stdout, "{}", test.id)?;
            }
            return Ok(0);
        }
        plan.tests
            .iter()
            .map(|test| test.id.clone())
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let options = match build_options(false) {
        Ok(options) => options,
        Err(message) => {
            writeln!(stderr, "scatto: {message}")?;
            return Ok(EXIT_USAGE);
        }
    };
    if matches.get_flag(ARG_PLAN) {
        for test in &selected {
            writeln!(stdout, "{test}")?;
        }
        return Ok(0);
    }
    let test_result = if matches.get_flag(ARG_AFFECTED) {
        project.test_selected(&options, &selected)
    } else {
        project.test(&options)
    };
    match test_result {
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
    if let Some(adapter_archive) = configured_net_adapter_archive()? {
        options = options.with_adapter_archive(adapter_archive);
    }
    if let Some(adapter_archive) = configured_http_server_adapter_archive()? {
        options = options.with_http_server_adapter_archive(adapter_archive);
    }
    if let Some(adapter_archive) = configured_sqlite_adapter_archive()? {
        options = options.with_sqlite_adapter_archive(adapter_archive);
    }
    if let Some(adapter_archive) = configured_compress_adapter_archive()? {
        options = options.with_compress_adapter_archive(adapter_archive);
    }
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

fn configured_net_adapter_archive() -> Result<Option<PathBuf>, String> {
    let executable = env::current_exe()
        .map_err(|error| format!("cannot locate the compiler executable: {error}"))?;
    let explicit = env::var_os("SCATTO_NET_ADAPTER_ARCHIVE").map(PathBuf::from);
    resolve_net_adapter_archive(explicit.as_deref(), &executable).map_err(|error| error.to_string())
}

fn configured_http_server_adapter_archive() -> Result<Option<PathBuf>, String> {
    let executable = env::current_exe()
        .map_err(|error| format!("cannot locate the compiler executable: {error}"))?;
    let explicit = env::var_os("SCATTO_HTTP_SERVER_ADAPTER_ARCHIVE").map(PathBuf::from);
    resolve_http_server_adapter_archive(explicit.as_deref(), &executable)
        .map_err(|error| error.to_string())
}

fn configured_sqlite_adapter_archive() -> Result<Option<PathBuf>, String> {
    let executable = env::current_exe()
        .map_err(|error| format!("cannot locate the compiler executable: {error}"))?;
    let explicit = env::var_os("SCATTO_SQLITE_ADAPTER_ARCHIVE").map(PathBuf::from);
    resolve_sqlite_adapter_archive(explicit.as_deref(), &executable)
        .map_err(|error| error.to_string())
}

fn configured_compress_adapter_archive() -> Result<Option<PathBuf>, String> {
    let executable = env::current_exe()
        .map_err(|error| format!("cannot locate the compiler executable: {error}"))?;
    let explicit = env::var_os("SCATTO_COMPRESS_ADAPTER_ARCHIVE").map(PathBuf::from);
    resolve_compress_adapter_archive(explicit.as_deref(), &executable).map_err(|error| {
        error
            .to_string()
            .replace("SCATTO_RUNTIME_ARCHIVE", "SCATTO_COMPRESS_ADAPTER_ARCHIVE")
            .replace("runtime archive", "compression adapter archive")
    })
}

fn configured_linker() -> PathBuf {
    env::var_os("CC")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("cc"))
}

fn write_project_error(error: &ProjectError, stderr: &mut impl Write) -> io::Result<u8> {
    writeln!(stderr, "scatto: {error}")?;
    Ok(error.exit_code())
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

    #[test]
    fn rewrite_scan_exposes_only_the_go_importer() {
        let accepted = command().try_get_matches_from([
            "scatto",
            "rewrite",
            "scan",
            "./legacy",
            "--from",
            "go",
            "--out",
            "./migration",
        ]);
        assert!(accepted.is_ok());

        let rejected = command().try_get_matches_from([
            "scatto",
            "rewrite",
            "scan",
            "./legacy",
            "--from",
            "python",
            "--out",
            "./migration",
        ]);
        assert!(rejected.is_err());
    }

    #[test]
    fn rewrite_scan_documents_its_output_and_execution_boundary() {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let code = run(
            ["scatto", "rewrite", "scan", "--help"],
            &mut stdout,
            &mut stderr,
        )
        .unwrap();

        assert_eq!(code, 0);
        let help = String::from_utf8(stdout).unwrap();
        assert!(help.contains("without executing its code"));
        assert!(help.contains("--from <LANGUAGE>"));
        assert!(help.contains("--out <NEW_DIR>"));
        assert!(stderr.is_empty());
    }

    #[test]
    fn rewrite_plan_has_explicit_read_only_help_and_json_flag() {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let code = run(
            ["scatto", "rewrite", "plan", "--help"],
            &mut stdout,
            &mut stderr,
        )
        .unwrap();
        assert_eq!(code, 0);
        let help = String::from_utf8(stdout).unwrap();
        assert!(help.contains("read-only migration order"));
        assert!(help.contains("--json"));
        assert!(stderr.is_empty());
    }

    #[test]
    fn rewrite_convert_documents_source_snapshot_and_staging_flags() {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let code = run(
            ["scatto", "rewrite", "convert", "--help"],
            &mut stdout,
            &mut stderr,
        )
        .unwrap();
        assert_eq!(code, 0);
        let help = String::from_utf8(stdout).unwrap();
        for expected in [
            "--module <IMPORT_PATH>",
            "--source <GO_ROOT>",
            "--out <NEW_DIR>",
            "--mode <mode>",
            "--json",
        ] {
            assert!(help.contains(expected), "missing {expected} in {help}");
        }
        assert!(stderr.is_empty());
    }

    #[test]
    fn rewrite_verify_requires_execution_approval_and_offline_mode() {
        let args = [
            "scatto",
            "rewrite",
            "verify",
            "/missing/migration",
            "--module",
            "example.test/app",
            "--source",
            "/missing/go",
            "--converted",
            "/missing/converted",
        ];
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let code = run(args, &mut stdout, &mut stderr).unwrap();
        assert_eq!(code, EXIT_USAGE);
        assert!(stdout.is_empty());
        assert!(String::from_utf8_lossy(&stderr).contains("--approve-execution"));

        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let code = run(
            [
                "scatto",
                "rewrite",
                "verify",
                "/missing/migration",
                "--module",
                "example.test/app",
                "--source",
                "/missing/go",
                "--converted",
                "/missing/converted",
                "--approve-execution",
            ],
            &mut stdout,
            &mut stderr,
        )
        .unwrap();
        assert_eq!(code, EXIT_USAGE);
        assert!(stdout.is_empty());
        assert!(String::from_utf8_lossy(&stderr).contains("--offline is required"));
    }

    #[test]
    fn rewrite_verify_help_names_fixture_scope_and_approval() {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let code = run(
            ["scatto", "rewrite", "verify", "--help"],
            &mut stdout,
            &mut stderr,
        )
        .unwrap();
        assert_eq!(code, 0);
        let help = String::from_utf8(stdout).unwrap();
        assert!(help.contains("bounded fixtures"));
        assert!(help.contains("--fixtures <JSON_FILE>"));
        assert!(help.contains("--approve-execution"));
        assert!(help.contains("--offline"));
        assert!(stderr.is_empty());
    }
}
