use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use scatto_build::{BuildError, BuildOptions, Project, ProjectError};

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
    BuildOptions::new("cc", runtime)
}

#[test]
fn check_collects_sorted_sources_and_returns_a_json_report() {
    let project = TempProject::new("check");
    project.write(
        "src/main.scatto",
        "import std.io\nfn main() -> Unit effects [Console] {\n    io.print_int(42)\n}\n",
    );
    project.write(
        "src/util/math.scatto",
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
        "src/main.scatto",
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
        project.write("src/main.scatto", source);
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
    project.write("src/main.scatto", "fn main() -> Int {\n    return 1\n}\n");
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
fn source_symlinks_are_rejected() {
    use std::os::unix::fs::symlink;

    let project = TempProject::new("symlink");
    project.write("src/main.scatto", "fn main() -> Unit {\n}\n");
    let outside = project.root.join("outside.scatto");
    fs::write(&outside, "fn leaked() -> Unit {\n}\n").unwrap();
    symlink(&outside, project.root.join("src/linked.scatto")).unwrap();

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
        "src/main.scatto",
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
            let options = BuildOptions::new(linker.as_ref().clone(), runtime.as_ref().clone());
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
