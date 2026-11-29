use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use scatto_build::{Project, propose_fix, test_plan};

static NEXT_ID: AtomicU64 = AtomicU64::new(0);
const SOURCE: &str = "import std.io\n\nfn main() -> Unit {\n}\n";
const CLEAN_MAIN: &str = "fn main() -> Unit {\n}\n";

struct TempProject(PathBuf);

impl TempProject {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "scatto-agent-actions-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let project = Self(root);
        project.write("scatto.toml", "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n");
        project.write("src/main.sctt", SOURCE);
        project
    }

    fn write(&self, path: &str, contents: &str) {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    fn open(&self) -> Project {
        Project::open(&self.0).unwrap()
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn add_tests(project: &TempProject) {
    project.write(
        "src/math.sctt",
        "pub fn answer() -> Int {\n    return 42\n}\n",
    );
    project.write("tests/smoke.sctt", "import math\nimport std.test\n\nfn test_answer() -> Unit {\n    test.assert_eq_int(42, math.answer())\n}\n");
    project.write(
        "tests/other.sctt",
        "import std.test\n\nfn test_unrelated() -> Unit {\n    test.assert_bool(true)\n}\n",
    );
}

#[test]
fn proposed_fix_is_safe_bounded_and_does_not_change_source() {
    let fixture = TempProject::new();
    let report = propose_fix(&fixture.open()).unwrap();
    assert!(report.dry_run);
    assert!(!report.analysis_complete);
    assert_eq!(
        report.diagnostics.len(),
        1,
        "unexpected diagnostics: {:?}",
        report.diagnostics
    );
    assert_eq!(report.diagnostics[0].code, "E2013");
    assert_eq!(
        report.edits.len(),
        1,
        "unexpected edits: {:?}",
        report.edits
    );
    let edit = &report.edits[0];
    assert_eq!(edit.path, "src/main.sctt");
    assert_eq!((edit.start_byte, edit.end_byte), (0, 14));
    assert_eq!(edit.replacement, "");
    assert_eq!(edit.applicability, "safe");
    assert_eq!(
        edit.source_hash,
        blake3::hash(SOURCE.as_bytes()).to_hex().to_string()
    );
    assert_eq!(edit.source_hash.len(), 64);
    assert_eq!(
        fs::read(fixture.0.join(Path::new("src/main.sctt"))).unwrap(),
        SOURCE.as_bytes()
    );
}

#[test]
fn test_plan_selects_dependents_and_falls_back_for_unknown_changes() {
    let fixture = TempProject::new();
    fixture.write("src/main.sctt", CLEAN_MAIN);
    add_tests(&fixture);
    let project = fixture.open();
    let plan = test_plan(&project, &["src/math.sctt".to_owned()]).unwrap();
    assert!(!plan.full_suite);
    assert_eq!(
        plan.tests.len(),
        1,
        "unexpected selection: {:?}",
        plan.tests
    );
    assert_eq!(plan.tests[0].id, "tests.smoke::test_answer");

    for changed in [
        vec!["scatto.toml".to_owned()],
        vec!["missing.sctt".to_owned()],
        vec![],
    ] {
        let plan = test_plan(&project, &changed).unwrap();
        assert!(plan.full_suite, "expected full suite for {changed:?}");
        assert_eq!(
            plan.tests.len(),
            2,
            "unexpected selection for {changed:?}: {:?}",
            plan.tests
        );
    }
}
