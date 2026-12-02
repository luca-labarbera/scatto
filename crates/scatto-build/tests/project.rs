use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use scatto_build::{BuildError, BuildOptions, BuildProfile, Project, ProjectError};

struct TempProject {
    root: PathBuf,
}

impl TempProject {
    fn new(label: &str) -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/tmp")
            .join(format!("build-{label}-{}-{unique}", std::process::id()));
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(
            root.join("scatto.toml"),
            "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n",
        )
        .unwrap();
        Self { root }
    }

    fn write(&self, relative: &str, source: &str) {
        let path = self.root.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, source).unwrap();
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn options(project: &TempProject) -> BuildOptions {
    let runtime = project.root.join("dummy-runtime.a");
    fs::write(&runtime, b"archive").unwrap();
    BuildOptions::new("cc", runtime).with_cache_root(project.root.join("cache"))
}

#[cfg(unix)]
fn write_exit_zero_linker(path: &Path) {
    use std::os::unix::fs::PermissionsExt;

    let script = "#!/bin/sh\nset -eu\noutput=\nwhile [ \"$#\" -gt 0 ]; do\n  if [ \"$1\" = \"-o\" ]; then\n    shift\n    output=$1\n  fi\n  shift\ndone\nprintf '#!/bin/sh\\nexit 0\\n' > \"$output\"\nchmod +x \"$output\"\n";
    fs::write(path, script).unwrap();
    let mut permissions = fs::metadata(path).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).unwrap();
}

#[test]
fn check_collects_sorted_sources_and_returns_a_json_report() {
    let project = TempProject::new("check");
    project.write(
        "src/main.sctt",
        "import std.io\nfn main() -> Unit effects [Console] {\n    io.print_int(42)\n}\n",
    );
    project.write(
        "src/util/math.sctt",
        "pub fn answer() -> Int {\n    return 42\n}\n",
    );

    let checked = Project::open(&project.root).unwrap().check().unwrap();

    assert!(checked.success());
    assert!(checked.checked().is_some());
    assert!(!checked.revision().is_empty());
    let json = checked.report().to_json_value().unwrap();
    assert_eq!(json["success"], true);
}

#[test]
fn effect_violation_is_a_check_diagnostic() {
    let project = TempProject::new("effect");
    project.write(
        "src/main.sctt",
        "import std.io\nfn main() -> Unit {\n    io.print_int(1)\n}\n",
    );

    let checked = Project::open(&project.root).unwrap().check().unwrap();

    assert!(!checked.success());
    assert!(checked.checked().is_none());
    assert_eq!(checked.report().diagnostics()[0].code.as_str(), "E3001");
}

#[test]
fn missing_entry_or_source_directory_is_a_project_error() {
    let project = TempProject::new("entry");
    let error = Project::open(&project.root).unwrap_err();
    assert!(matches!(error, ProjectError::EntrySourceMissing(_)));

    let empty = TempProject::new("no-src");
    fs::remove_dir_all(empty.root.join("src")).unwrap();
    assert!(matches!(
        Project::open(&empty.root),
        Err(ProjectError::SourceDirectoryMissing(_))
    ));
}

#[test]
fn legacy_source_extension_is_neither_an_entry_nor_a_module() {
    let project = TempProject::new("legacy-extension");
    project.write("src/main.scatto", "fn main() -> Unit {\n}\n");

    assert!(matches!(
        Project::open(&project.root),
        Err(ProjectError::EntrySourceMissing(path))
            if path.ends_with("src/main.sctt")
    ));

    project.write("src/main.sctt", "fn main() -> Unit {\n}\n");
    project.write("src/legacy.scatto", "pub fn legacy() -> Unit {\n}\n");
    project.write("tests/legacy.scatto", "fn test_legacy() -> Unit {\n}\n");
    let opened = Project::open(&project.root).unwrap();
    assert_eq!(opened.source_paths(true).unwrap(), ["src/main.sctt"]);
}

#[test]
fn invalid_main_signatures_report_e6003_before_codegen() {
    for (label, source, expected_message) in [
        (
            "missing",
            "fn helper() -> Unit {\n}\n",
            "does not define `main`",
        ),
        (
            "parameter",
            "fn main(_value: Int) -> Unit {\n}\n",
            "must not declare parameters",
        ),
        (
            "return",
            "fn main() -> Int {\n    return 0\n}\n",
            "must return Unit",
        ),
    ] {
        let project = TempProject::new(label);
        project.write("src/main.sctt", source);
        let options = options(&project);
        let error = Project::open(&project.root)
            .unwrap()
            .build(&options)
            .unwrap_err();
        let report = error.diagnostics().expect("entry diagnostics");

        assert_eq!(report.diagnostics().len(), 1, "{label}");
        assert_eq!(report.diagnostics()[0].code.as_str(), "E6003");
        assert!(
            report.diagnostics()[0].message.contains(expected_message),
            "{label}: {}",
            report.diagnostics()[0].message
        );
    }
}

#[test]
fn failed_build_never_creates_or_replaces_the_artifact() {
    let project = TempProject::new("stale");
    project.write("src/main.sctt", "fn main() -> Int {\n    return 1\n}\n");
    let artifact = project.root.join("dist/program");
    fs::create_dir_all(artifact.parent().unwrap()).unwrap();
    fs::write(&artifact, b"old").unwrap();
    let options = options(&project);

    let error = Project::open(&project.root)
        .unwrap()
        .build(&options)
        .unwrap_err();

    assert!(matches!(error, BuildError::Diagnostics(_)));
    assert_eq!(fs::read(&artifact).unwrap(), b"old");
}

#[cfg(unix)]
#[test]
fn identical_projects_reuse_and_recover_the_content_addressed_cache() {
    let first = TempProject::new("cache-first");
    let second = TempProject::new("cache-second");
    let source = "import std.io\nfn main() -> Unit effects [Console] {\n    io.print_int(42)\n}\n";
    first.write("src/main.sctt", source);
    second.write("src/main.sctt", source);

    let runtime = first.root.join("dummy-runtime.a");
    fs::write(&runtime, b"archive").unwrap();
    let linker = first.root.join("fake-linker");
    write_exit_zero_linker(&linker);
    let cache_root = first.root.join("shared-cache");
    let options = BuildOptions::new(&linker, &runtime).with_cache_root(&cache_root);

    let initial = Project::open(&first.root).unwrap().build(&options).unwrap();
    assert!(!initial.cache_hit);
    let reused = Project::open(&second.root)
        .unwrap()
        .build(&options)
        .unwrap();
    assert!(reused.cache_hit);
    assert!(!reused.cache_corruption_recovered);
    assert_eq!(
        std::process::Command::new(&reused.artifact)
            .status()
            .unwrap()
            .code(),
        Some(0)
    );

    let cached = fs::read_dir(cache_root.join("executables"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.extension()
                .is_some_and(|extension| extension == "artifact")
        })
        .expect("cached executable");
    fs::write(&cached, b"corrupt").unwrap();

    let rebuilt = Project::open(&second.root)
        .unwrap()
        .build(&options)
        .unwrap();
    assert!(!rebuilt.cache_hit);
    assert!(rebuilt.cache_corruption_recovered);
    let recovered = Project::open(&second.root)
        .unwrap()
        .build(&options)
        .unwrap();
    assert!(recovered.cache_hit);
}

#[cfg(unix)]
#[test]
fn cache_keys_separate_profile_and_runtime_identity() {
    let project = TempProject::new("cache-identity");
    project.write(
        "src/main.sctt",
        "import std.io\nfn main() -> Unit effects [Console] {\n    io.print_int(42)\n}\n",
    );
    let runtime = project.root.join("dummy-runtime.a");
    fs::write(&runtime, b"archive-v1").unwrap();
    let linker = project.root.join("fake-linker");
    write_exit_zero_linker(&linker);
    let cache_root = project.root.join("cache");
    let mut options = BuildOptions::new(&linker, &runtime).with_cache_root(&cache_root);

    let open = || Project::open(&project.root).unwrap();
    assert!(!open().build(&options).unwrap().cache_hit);
    assert!(open().build(&options).unwrap().cache_hit);

    options.profile = BuildProfile::Release;
    assert!(!open().build(&options).unwrap().cache_hit);
    assert!(open().build(&options).unwrap().cache_hit);

    fs::write(&runtime, b"archive-v2").unwrap();
    assert!(!open().build(&options).unwrap().cache_hit);
    assert!(open().build(&options).unwrap().cache_hit);
}

#[cfg(unix)]
#[test]
fn release_cache_separates_effective_optimization_switches() {
    const CHILD: &str = "SCATTO_INLINE_CACHE_TEST_CHILD";

    if std::env::var_os(CHILD).is_some() {
        let root = PathBuf::from(std::env::var_os("SCATTO_INLINE_CACHE_PROJECT").unwrap());
        let expected_hit = std::env::var("SCATTO_INLINE_CACHE_EXPECT_HIT").unwrap() == "1";
        let cache_root = root.join("cache");
        let mut options = BuildOptions::new(root.join("fake-linker"), root.join("dummy-runtime.a"))
            .with_cache_root(cache_root);
        options.profile = BuildProfile::Release;
        let output = Project::open(&root).unwrap().build(&options).unwrap();
        assert_eq!(output.cache_hit, expected_hit);
        return;
    }

    let project = TempProject::new("inline-cache-switches");
    project.write(
        "src/main.sctt",
        "import std.io\nfn main() -> Unit effects [Console] {\n    io.print_int(42)\n}\n",
    );
    fs::write(project.root.join("dummy-runtime.a"), b"archive-v1").unwrap();
    write_exit_zero_linker(&project.root.join("fake-linker"));

    let test_binary = std::env::current_exe().unwrap();
    assert!(
        !project.root.join("cache").exists(),
        "fresh cache root already exists: {}",
        project.root.display()
    );
    for (inline, range, condition, local_ssa, expected_hit) in [
        ("1", "1", "1", "1", false),
        ("0", "1", "1", "1", false),
        ("1", "0", "1", "1", false),
        ("1", "off", "1", "1", true),
        ("1", "1", "0", "1", false),
        ("1", "1", "off", "1", true),
        ("1", "1", "false", "1", true),
        ("1", "1", "1", "1", true),
        ("1", "1", "true", "1", true),
        ("1", "1", "1", "0", false),
        ("1", "1", "1", "off", true),
        ("1", "1", "1", "false", true),
        ("1", "1", "1", "1", true),
        ("1", "1", "1", "true", true),
        ("1", "1", "1", "0", true),
    ] {
        let mut command = std::process::Command::new(&test_binary);
        command
            .args([
                "--exact",
                "release_cache_separates_effective_optimization_switches",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("SCATTO_INLINE_CACHE_PROJECT", &project.root)
            .env(
                "SCATTO_INLINE_CACHE_EXPECT_HIT",
                if expected_hit { "1" } else { "0" },
            )
            .env("SCATTO_OPT_INLINE", inline)
            .env("SCATTO_OPT_RANGE", range)
            .env("SCATTO_OPT_CONDITION", condition)
            .env("SCATTO_OPT_LOCAL_SSA", local_ssa)
            .env("SCATTO_OPT_MAP_UNIQUE", "0");
        let child = command.spawn().unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "child build with inline={inline}, range={range}, condition={condition}, and local_ssa={local_ssa} failed\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[cfg(unix)]
#[test]
fn source_symlinks_are_rejected() {
    use std::os::unix::fs::symlink;

    let project = TempProject::new("symlink");
    project.write("src/main.sctt", "fn main() -> Unit {\n}\n");
    let outside = project.root.join("outside.sctt");
    fs::write(&outside, "fn leaked() -> Unit {\n}\n").unwrap();
    symlink(&outside, project.root.join("src/linked.sctt")).unwrap();

    let error = Project::open(&project.root).unwrap().check().unwrap_err();

    assert!(matches!(error, ProjectError::SymlinkNotAllowed(_)));
}

#[cfg(unix)]
#[test]
fn concurrent_builds_are_serialized_by_the_project_lock() {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::{Arc, Barrier};
    use std::thread;

    let project = TempProject::new("concurrent");
    project.write(
        "src/main.sctt",
        "import std.io\nfn main() -> Unit effects [Console] {\n    io.print_int(42)\n}\n",
    );
    let runtime = project.root.join("dummy-runtime.a");
    fs::write(&runtime, b"archive").unwrap();
    let linker = project.root.join("fake-linker");
    let active = project.root.join("linker-active");
    let overlap = project.root.join("linker-overlap");
    let script = format!(
        "#!/bin/sh\n\
         set -eu\n\
         marker={}\n\
         overlap={}\n\
         if [ -e \"$marker\" ]; then\n\
           : > \"$overlap\"\n\
           exit 42\n\
         fi\n\
         : > \"$marker\"\n\
         trap 'rm -f \"$marker\"' EXIT\n\
         sleep 0.35\n\
         output=\n\
         while [ \"$#\" -gt 0 ]; do\n\
           if [ \"$1\" = \"-o\" ]; then\n\
             shift\n\
             output=$1\n\
           fi\n\
           shift\n\
         done\n\
         printf '#!/bin/sh\\nexit 0\\n' > \"$output\"\n\
         chmod +x \"$output\"\n",
        shell_quote(&active),
        shell_quote(&overlap)
    );
    fs::write(&linker, script).unwrap();
    let mut permissions = fs::metadata(&linker).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&linker, permissions).unwrap();

    let barrier = Arc::new(Barrier::new(2));
    let root = Arc::new(project.root.clone());
    let linker = Arc::new(linker);
    let runtime = Arc::new(runtime);
    let mut handles = Vec::new();
    for _ in 0..2 {
        let barrier = Arc::clone(&barrier);
        let root = Arc::clone(&root);
        let linker = Arc::clone(&linker);
        let runtime = Arc::clone(&runtime);
        handles.push(thread::spawn(move || {
            barrier.wait();
            let options = BuildOptions::new(linker.as_ref().clone(), runtime.as_ref().clone())
                .with_cache_root(Arc::clone(&root).join("cache"));
            Project::open(root.as_ref())
                .unwrap()
                .build(&options)
                .map(|_| ())
                .map_err(|error| error.to_string())
        }));
    }

    for handle in handles {
        handle.join().unwrap().unwrap();
    }

    assert!(!overlap.exists(), "two linkers ran at the same time");
    assert!(project.root.join("dist/program").is_file());
    assert_eq!(
        fs::read_dir(project.root.join(".scatto/tmp"))
            .unwrap()
            .count(),
        0,
        "intermediate objects must be removed"
    );
}

#[cfg(unix)]
fn shell_quote(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "'\"'\"'"))
}

#[cfg(unix)]
#[test]
fn test_runner_orders_tests_and_reports_failures_and_timeouts() {
    use std::os::unix::fs::PermissionsExt;

    let project = TempProject::new("test-runner");
    project.write(
        "scatto.toml",
        // Allow newly linked test scripts to start on a busy build host.
        "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[test]\ntimeout_ms = 2000\n",
    );
    project.write("src/main.sctt", "fn main() -> Unit {\n}\n");
    project.write(
        "tests/alpha.sctt",
        "import std.test\n\nfn test_first() -> Unit {\n    test.assert_bool(true)\n}\n\nfn test_second() -> Unit {\n    test.assert_eq_int(2, 2)\n}\n",
    );
    project.write(
        "tests/smoke.sctt",
        "import std.test\n\nfn test_pass() -> Unit {\n    test.assert_eq_int(1, 1)\n}\n\nfn test_fail() -> Unit {\n    test.assert_bool(false)\n}\n\nfn test_timeout() -> Unit {\n}\n",
    );
    let runtime = project.root.join("dummy-runtime.a");
    fs::write(&runtime, b"archive").unwrap();
    let linker = project.root.join("fake-test-linker");
    let script = "#!/bin/sh\nset -eu\noutput=\nwhile [ \"$#\" -gt 0 ]; do\n  if [ \"$1\" = \"-o\" ]; then\n    shift\n    output=$1\n  fi\n  shift\ndone\ncase \"$output\" in\n  *test-0000*) body='exit 0' ;;\n  *test-0001*) body='exit 0' ;;\n  *test-0002*) body='exit 0' ;;\n  *test-0003*) body='printf bad; printf err >&2; exit 1' ;;\n  *test-0004*) body='printf started; sleep 5' ;;\n  *) body='exit 99' ;;\nesac\nprintf '#!/bin/sh\\n%s\\n' \"$body\" > \"$output\"\nchmod +x \"$output\"\n";
    fs::write(&linker, script).unwrap();
    let mut permissions = fs::metadata(&linker).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&linker, permissions).unwrap();
    let options = BuildOptions::new(&linker, &runtime).with_cache_root(project.root.join("cache"));

    let report = Project::open(&project.root)
        .unwrap()
        .test(&options)
        .unwrap();

    assert_eq!(report.passed(), 3, "{:#?}", report.results);
    assert_eq!(report.failed(), 2);
    assert_eq!(report.results[0].id, "tests.alpha::test_first");
    assert!(report.results[0].passed);
    assert_eq!(report.results[1].id, "tests.alpha::test_second");
    assert!(report.results[1].passed);
    assert_eq!(report.results[2].id, "tests.smoke::test_pass");
    assert!(report.results[2].passed);
    assert_eq!(report.results[3].id, "tests.smoke::test_fail");
    assert!(!report.results[3].passed);
    assert_eq!(report.results[3].exit_code, Some(1));
    assert_eq!(report.results[3].stdout, "bad");
    assert_eq!(report.results[3].stderr, "err");
    assert_eq!(report.results[4].id, "tests.smoke::test_timeout");
    assert!(report.results[4].timed_out);
    assert_eq!(report.results[4].stdout, "started");
    assert!(!project.root.join(".scatto/test").exists());
}

#[test]
fn invalid_test_signatures_and_production_std_test_imports_are_rejected() {
    let project = TempProject::new("test-contract");
    project.write("src/main.sctt", "import std.test\nfn main() -> Unit {\n}\n");
    let checked = Project::open(&project.root).unwrap().check().unwrap();
    assert_eq!(checked.report().diagnostics()[0].code.as_str(), "E1001");

    project.write("src/main.sctt", "fn main() -> Unit {\n}\n");
    project.write(
        "tests/invalid.sctt",
        "fn test_bad(_value: Int) -> Unit {\n}\n",
    );
    project.write(
        "tests/return.sctt",
        "fn test_wrong_return() -> Int {\n    return 1\n}\n",
    );
    let runtime = project.root.join("dummy-runtime.a");
    fs::write(&runtime, b"archive").unwrap();
    let error = Project::open(&project.root)
        .unwrap()
        .test(&BuildOptions::new("cc", runtime).with_cache_root(project.root.join("cache")))
        .unwrap_err();
    let report = error.diagnostics().expect("E6004 diagnostics");
    assert_eq!(report.diagnostics().len(), 2);
    assert!(
        report
            .diagnostics()
            .iter()
            .all(|diagnostic| diagnostic.code.as_str() == "E6004")
    );
}
