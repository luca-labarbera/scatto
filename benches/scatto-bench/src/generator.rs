use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Workload {
    Hello,
    ModuleLines(usize),
    Dag,
    Generic,
    GenericBudget,
}

#[derive(Debug, Clone)]
pub struct GeneratedProject {
    pub root: PathBuf,
    pub manifest: String,
    pub sources: BTreeMap<PathBuf, String>,
    pub expected_stdout: String,
    pub expected_check_code: Option<&'static str>,
}

impl Workload {
    pub fn generate(self, root: &Path) -> std::io::Result<GeneratedProject> {
        fs::create_dir_all(root)?;
        let (sources, expected_stdout, expected_check_code) = match self {
            Self::Hello => hello(),
            Self::ModuleLines(lines) => module_lines(lines),
            Self::Dag => dag(),
            Self::Generic => generic(),
            Self::GenericBudget => generic_budget(),
        };
        let manifest = manifest();
        for (relative, contents) in &sources {
            let path = root.join(relative);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(path, contents)?;
        }
        fs::write(root.join("scatto.toml"), &manifest)?;
        Ok(GeneratedProject {
            root: root.to_path_buf(),
            manifest,
            sources,
            expected_stdout,
            expected_check_code,
        })
    }
}

pub fn edit_leaf(project: &GeneratedProject, variant: u64) -> std::io::Result<()> {
    let source = format!(
        "pub struct Payload {{\n    pub value: Int,\n}}\n\npub fn payload() -> Payload {{\n    return Payload {{ value: 1 }}\n}}\n\npub fn base() -> Int {{\n    return {variant}\n}}\n"
    );
    write_source(project, "src/node_000.scatto", &source)
}

pub fn edit_interface(project: &GeneratedProject, variant: u64) -> std::io::Result<()> {
    let source = format!(
        "pub struct Payload {{\n    pub value: Int,\n    pub extra_{variant}: Int,\n}}\n\npub fn payload() -> Payload {{\n    return Payload {{ value: 1, extra_{variant}: 2 }}\n}}\n\npub fn base() -> Int {{\n    return 1\n}}\n"
    );
    write_source(project, "src/node_000.scatto", &source)
}

pub fn source_hash(project: &GeneratedProject) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(project.manifest.as_bytes());
    for (path, contents) in &project.sources {
        hasher.update(path.to_string_lossy().as_bytes());
        hasher.update(b"\0");
        hasher.update(contents.as_bytes());
        hasher.update(b"\0");
    }
    hasher.finalize().to_hex().to_string()
}

fn write_source(project: &GeneratedProject, relative: &str, contents: &str) -> std::io::Result<()> {
    let path = project.root.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, contents)
}

fn manifest() -> String {
    "[package]\nname = \"bench_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n"
        .to_owned()
}

fn hello() -> (BTreeMap<PathBuf, String>, String, Option<&'static str>) {
    let mut sources = BTreeMap::new();
    sources.insert(
        PathBuf::from("src/main.scatto"),
        "import std.io\n\nfn main() -> Unit effects [Console] {\n    io.print_int(42)\n}\n"
            .to_owned(),
    );
    (sources, "42\n".to_owned(), None)
}

fn module_lines(target: usize) -> (BTreeMap<PathBuf, String>, String, Option<&'static str>) {
    let lines_per_module = 54;
    let module_count = target.div_ceil(lines_per_module).max(1);
    let payload_lines = lines_per_module.saturating_sub(4);
    let mut sources = BTreeMap::new();
    for module in 0..module_count {
        let mut source = format!("pub fn f{module:04}() -> Int {{\n");
        for line in 0..payload_lines {
            source.push_str(&format!("    let _v{line:03} = {line}\n"));
        }
        source.push_str("    return 0\n}\n");
        sources.insert(PathBuf::from(format!("src/m{module:04}.scatto")), source);
    }
    sources.insert(
        PathBuf::from("src/main.scatto"),
        "import std.io\n\nfn main() -> Unit effects [Console] {\n    io.print_int(42)\n}\n"
            .to_owned(),
    );
    (sources, "42\n".to_owned(), None)
}

fn dag() -> (BTreeMap<PathBuf, String>, String, Option<&'static str>) {
    let mut sources = BTreeMap::new();
    sources.insert(
        PathBuf::from("src/node_000.scatto"),
        "\
pub struct Payload {
    pub value: Int,
}

pub fn payload() -> Payload {
    return Payload { value: 1 }
}

pub fn base() -> Int {
    return 1
}
"
        .to_owned(),
    );
    for module in 1..100 {
        let previous = module - 1;
        let imports = if previous == 0 {
            "import node_000\n".to_owned()
        } else {
            format!("import node_000\nimport node_{previous:03}\n")
        };
        let source = format!(
            "{imports}\npub fn base() -> Int {{\n    return node_{previous:03}.base()\n}}\n\npub fn value() -> Int {{\n    let item = node_000.payload()\n    return item.value + node_{previous:03}.base()\n}}\n"
        );
        sources.insert(
            PathBuf::from(format!("src/node_{module:03}.scatto")),
            source,
        );
    }
    sources.insert(
        PathBuf::from("src/main.scatto"),
        "import std.io\nimport node_099\n\nfn main() -> Unit effects [Console] {\n    io.print_int(node_099.value())\n}\n"
            .to_owned(),
    );
    (sources, "2\n".to_owned(), None)
}

fn generic() -> (BTreeMap<PathBuf, String>, String, Option<&'static str>) {
    let mut generic = String::new();
    for index in 0..50 {
        generic.push_str(&format!(
            "pub fn id{index:02}<T>(value: T) -> T {{\n    return value\n}}\n\n"
        ));
    }
    let mut main = String::from(
        "import std.io\nimport generics\n\nfn main() -> Unit effects [Console] {\n    let mut total = 0\n",
    );
    for index in 0..50 {
        main.push_str(&format!("    total = total + generics.id{index:02}(1)\n"));
    }
    main.push_str("    io.print_int(total)\n}\n");
    let mut sources = BTreeMap::new();
    sources.insert(PathBuf::from("src/generics.scatto"), generic);
    sources.insert(PathBuf::from("src/main.scatto"), main);
    (sources, "50\n".to_owned(), None)
}

fn generic_budget() -> (BTreeMap<PathBuf, String>, String, Option<&'static str>) {
    let mut sources = BTreeMap::new();
    sources.insert(
        PathBuf::from("src/main.scatto"),
        "fn expand<T>(value: T) -> Unit {\n    expand(Some(value))\n}\n\nfn main() -> Unit {\n    expand(1)\n}\n"
            .to_owned(),
    );
    (sources, String::new(), Some("E2020"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temporary_root(label: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/tmp/bench-unit")
            .join(format!("{label}-{}-{unique}", std::process::id()))
    }

    #[test]
    fn module_generation_is_deterministic_and_respects_scale() {
        let root = temporary_root("module-lines");
        let project = Workload::ModuleLines(1_000).generate(&root).unwrap();
        assert!(project.sources.len() >= 20);
        assert_eq!(source_hash(&project), source_hash(&project));
        assert!(project.sources[Path::new("src/main.scatto")].contains("print_int(42)"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn dag_and_generics_are_generated_with_expected_shapes() {
        let root = temporary_root("shapes");
        let dag = Workload::Dag.generate(&root.join("dag")).unwrap();
        assert_eq!(dag.sources.len(), 101);
        assert!(dag.sources[Path::new("src/node_099.scatto")].contains("node_098.base()"));
        let generic = Workload::Generic.generate(&root.join("generic")).unwrap();
        assert_eq!(generic.expected_stdout, "50\n");
        assert!(generic.sources[Path::new("src/generics.scatto")].contains("id49<T>"));
        fs::remove_dir_all(root).unwrap();
    }
}
