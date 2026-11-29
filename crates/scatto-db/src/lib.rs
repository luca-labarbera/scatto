//! Salsa-backed semantic queries and revision-bound workspace overlays.

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::sync::Arc;

use salsa::{Database as _, Setter as _};
use scatto_hir::{
    Analysis, AnalysisOptions, ModuleSource, ParsedModuleSource, analyze_parsed_with_options,
};
use scatto_interface::{PackageInterface, compute as compute_interfaces};
use scatto_syntax::SyntaxDiagnostic;
use scatto_types::{CheckResult, check};

mod navigation;

pub use navigation::{DefinitionInfo, HoverInfo, definition, hover};

pub const DB_SCHEMA_VERSION: u32 = 1;
pub const EDITION: &str = "2026";

#[salsa::input(debug)]
pub struct SourceInput {
    #[returns(deref)]
    pub path: String,
    #[returns(deref)]
    pub text: String,
}

#[salsa::input(debug)]
pub struct WorkspaceInput {
    #[returns(ref)]
    pub sources: Vec<SourceInput>,
    pub test_mode: bool,
    #[returns(deref)]
    pub scope_fingerprint: String,
}

#[salsa::tracked(returns(clone), no_eq)]
pub fn analyzed_workspace(db: &dyn salsa::Database, workspace: WorkspaceInput) -> Arc<Analysis> {
    let modules = workspace
        .sources(db)
        .iter()
        .map(|source| {
            let parsed = parsed_source(db, *source);
            ParsedModuleSource::from_parse(source.path(db), parsed.parse.clone())
        })
        .collect::<Vec<_>>();
    Arc::new(analyze_parsed_with_options(
        modules,
        AnalysisOptions {
            test_mode: *workspace.test_mode(db),
        },
    ))
}

#[derive(Debug, Clone)]
pub struct SourceParse {
    pub tree_hash: String,
    pub node_count: usize,
    pub parse: Arc<scatto_syntax::ParseSnapshot>,
}

impl SourceParse {
    pub fn diagnostics(&self) -> &[SyntaxDiagnostic] {
        self.parse.diagnostics()
    }
}

#[salsa::tracked(returns(clone), no_eq)]
pub fn parsed_source(db: &dyn salsa::Database, source: SourceInput) -> Arc<SourceParse> {
    let parsed = scatto_syntax::parse(source.text(db));
    let tree_hash = blake3::hash(parsed.syntax.text().to_string().as_bytes())
        .to_hex()
        .to_string();
    let node_count = parsed.syntax.descendants().count();
    let parse = Arc::new(scatto_syntax::ParseSnapshot::new(parsed));
    Arc::new(SourceParse {
        tree_hash,
        node_count,
        parse,
    })
}

#[salsa::tracked(returns(clone))]
pub fn workspace_revision(db: &dyn salsa::Database, workspace: WorkspaceInput) -> String {
    revision_scoped(
        workspace
            .sources(db)
            .iter()
            .map(|source| (source.path(db), source.text(db))),
        workspace.scope_fingerprint(db),
    )
}

#[salsa::tracked(returns(clone), no_eq)]
pub fn checked_workspace(db: &dyn salsa::Database, workspace: WorkspaceInput) -> Arc<CheckResult> {
    Arc::new(check(&analyzed_workspace(db, workspace)))
}

#[salsa::tracked(returns(clone), no_eq)]
pub fn interface_workspace(
    db: &dyn salsa::Database,
    workspace: WorkspaceInput,
) -> Option<Arc<PackageInterface>> {
    let analysis = analyzed_workspace(db, workspace);
    if analysis.has_errors() {
        return None;
    }
    let sources = workspace
        .sources(db)
        .iter()
        .map(|source| ModuleSource::new(source.path(db), source.text(db)))
        .collect::<Vec<_>>();
    compute_interfaces(&analysis, &sources).ok().map(Arc::new)
}

#[salsa::db]
#[derive(Clone, Default)]
pub struct ScattoDatabase {
    storage: salsa::Storage<Self>,
}

#[salsa::db]
impl salsa::Database for ScattoDatabase {}

pub struct WorkspaceState {
    db: ScattoDatabase,
    workspace: WorkspaceInput,
    files: BTreeMap<String, SourceInput>,
}

#[derive(Debug, Clone)]
pub struct SemanticSnapshot {
    pub revision: String,
    pub analysis: Arc<Analysis>,
    pub checked: Arc<CheckResult>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaleRevision {
    expected: String,
    actual: String,
}

impl StaleRevision {
    pub fn expected(&self) -> &str {
        &self.expected
    }

    pub fn actual(&self) -> &str {
        &self.actual
    }
}

impl fmt::Display for StaleRevision {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "stale revision: expected {}, current {}",
            self.expected, self.actual
        )
    }
}

impl Error for StaleRevision {}

impl WorkspaceState {
    pub fn new() -> Self {
        Self::with_options(AnalysisOptions::default())
    }

    pub fn with_options(options: AnalysisOptions) -> Self {
        Self::with_scoped_options(options, "")
    }

    pub fn with_scoped_options(
        options: AnalysisOptions,
        scope_fingerprint: impl Into<String>,
    ) -> Self {
        let db = ScattoDatabase::default();
        let workspace =
            WorkspaceInput::new(&db, Vec::new(), options.test_mode, scope_fingerprint.into());
        Self {
            db,
            workspace,
            files: BTreeMap::new(),
        }
    }

    pub fn from_sources(
        sources: impl IntoIterator<Item = (String, String)>,
    ) -> Result<Self, String> {
        Self::from_sources_with_options(sources, AnalysisOptions::default())
    }

    pub fn from_sources_with_options(
        sources: impl IntoIterator<Item = (String, String)>,
        options: AnalysisOptions,
    ) -> Result<Self, String> {
        Self::from_sources_with_scope_options(sources, options, "")
    }

    pub fn from_sources_with_scope_options(
        sources: impl IntoIterator<Item = (String, String)>,
        options: AnalysisOptions,
        scope_fingerprint: impl Into<String>,
    ) -> Result<Self, String> {
        let mut state = Self::with_scoped_options(options, scope_fingerprint);
        let mut sorted = sources.into_iter().collect::<Vec<_>>();
        sorted.sort_by(|left, right| left.0.cmp(&right.0));
        for (path, text) in sorted {
            state.upsert(path, text)?;
        }
        Ok(state)
    }

    pub fn upsert(
        &mut self,
        path: impl Into<String>,
        text: impl Into<String>,
    ) -> Result<(), String> {
        let path = path.into();
        if !valid_path(&path) {
            return Err(format!("invalid workspace source path: {path}"));
        }
        let text = text.into();
        if let Some(source) = self.files.get(&path).copied() {
            source.set_text(&mut self.db).to(text);
            return Ok(());
        }
        let source = SourceInput::new(&self.db, path.clone(), text);
        self.files.insert(path, source);
        let sources = self.files.values().copied().collect::<Vec<_>>();
        self.workspace.set_sources(&mut self.db).to(sources);
        Ok(())
    }

    pub fn remove(&mut self, path: &str) -> Result<bool, String> {
        if self.files.remove(path).is_none() {
            return Ok(false);
        }
        let sources = self.files.values().copied().collect::<Vec<_>>();
        self.workspace.set_sources(&mut self.db).to(sources);
        Ok(true)
    }

    pub fn text(&self, path: &str) -> Option<&str> {
        self.files.get(path).map(|source| source.text(&self.db))
    }

    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.files.keys().map(String::as_str)
    }

    pub fn analysis(&self) -> Arc<Analysis> {
        analyzed_workspace(&self.db, self.workspace)
    }

    pub fn checked(&self) -> Arc<CheckResult> {
        checked_workspace(&self.db, self.workspace)
    }

    pub fn interface(&self) -> Option<Arc<PackageInterface>> {
        interface_workspace(&self.db, self.workspace)
    }

    pub fn parse(&self, path: &str) -> Option<Arc<SourceParse>> {
        self.files
            .get(path)
            .map(|source| parsed_source(&self.db, *source))
    }

    pub fn snapshot(&self) -> SemanticSnapshot {
        SemanticSnapshot {
            revision: workspace_revision(&self.db, self.workspace),
            analysis: self.analysis(),
            checked: self.checked(),
        }
    }

    pub fn snapshot_at(&self, expected_revision: &str) -> Result<SemanticSnapshot, StaleRevision> {
        let snapshot = self.snapshot();
        if snapshot.revision == expected_revision {
            Ok(snapshot)
        } else {
            Err(StaleRevision {
                expected: expected_revision.to_owned(),
                actual: snapshot.revision,
            })
        }
    }

    pub fn hover(&self, path: &str, byte_offset: usize) -> Option<HoverInfo> {
        let snapshot = self.snapshot();
        let source = self.text(path)?;
        navigation::hover(
            &snapshot.analysis,
            Some(&snapshot.checked),
            path,
            source,
            byte_offset,
        )
    }

    pub fn definition(&self, path: &str, byte_offset: usize) -> Option<DefinitionInfo> {
        let snapshot = self.snapshot();
        let source = self.text(path)?;
        navigation::definition(
            &snapshot.analysis,
            Some(&snapshot.checked),
            path,
            source,
            byte_offset,
        )
    }

    pub fn revision(&self) -> String {
        workspace_revision(&self.db, self.workspace)
    }

    pub fn cancel(&self) {
        self.db.cancellation_token().cancel();
    }

    pub fn database(&self) -> &ScattoDatabase {
        &self.db
    }
}

impl Default for WorkspaceState {
    fn default() -> Self {
        Self::new()
    }
}

pub fn revision<'a>(sources: impl IntoIterator<Item = (&'a str, &'a str)>) -> String {
    revision_scoped(sources, "")
}

pub fn revision_scoped<'a>(
    sources: impl IntoIterator<Item = (&'a str, &'a str)>,
    scope_fingerprint: &str,
) -> String {
    let mut sorted = sources.into_iter().collect::<Vec<_>>();
    sorted.sort_by(|left, right| left.0.cmp(right.0));
    let mut hasher = blake3::Hasher::new();
    field(&mut hasher, b"scatto-db-revision");
    field(&mut hasher, DB_SCHEMA_VERSION.to_string().as_bytes());
    field(&mut hasher, env!("CARGO_PKG_VERSION").as_bytes());
    field(&mut hasher, EDITION.as_bytes());
    field(&mut hasher, scope_fingerprint.as_bytes());
    for (path, text) in sorted {
        field(&mut hasher, path.as_bytes());
        field(&mut hasher, text.as_bytes());
    }
    hasher.finalize().to_hex().to_string()
}

fn field(hasher: &mut blake3::Hasher, value: &[u8]) {
    hasher.update(&(value.len() as u64).to_le_bytes());
    hasher.update(value);
}

fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && path
            .split('/')
            .all(|component| !component.is_empty() && component != "." && component != "..")
}

#[cfg(test)]
mod tests {
    use super::*;
    use salsa::Cancelled;

    fn state() -> WorkspaceState {
        WorkspaceState::from_sources([
            (
                "src/main.sctt".to_owned(),
                "import util\nfn main() -> Unit {\n    let _value = util.answer()\n}\n".to_owned(),
            ),
            (
                "src/util.sctt".to_owned(),
                "pub fn answer() -> Int {\n    return 42\n}\n".to_owned(),
            ),
        ])
        .expect("workspace")
    }

    #[test]
    fn repeated_queries_reuse_the_same_memoized_result() {
        let state = state();
        let first = state.checked();
        let second = state.checked();
        let first_parse = state.parse("src/main.sctt").expect("main parse");
        let second_parse = state.parse("src/main.sctt").expect("main parse");
        assert!(Arc::ptr_eq(&first, &second));
        assert!(Arc::ptr_eq(&first_parse, &second_parse));
        assert!(first_parse.node_count > 1);
        assert!(first.program.is_some());
    }

    #[test]
    fn warm_edit_matches_a_clean_database() {
        let mut warm = state();
        assert!(warm.checked().program.is_some());
        warm.upsert(
            "src/util.sctt",
            "pub fn answer() -> Int {\n    return 7\n}\n",
        )
        .expect("edit");
        let warm_result = warm.checked();
        let mut clean = state();
        clean
            .upsert(
                "src/util.sctt",
                "pub fn answer() -> Int {\n    return 7\n}\n",
            )
            .expect("clean edit");
        let clean_result = clean.checked();
        assert_eq!(warm_result.diagnostics, clean_result.diagnostics);
        assert_eq!(
            warm_result.program.is_some(),
            clean_result.program.is_some()
        );
        assert_ne!(warm.revision(), state().revision());
    }

    #[test]
    fn editing_one_source_keeps_unrelated_file_queries_memoized() {
        let mut state = state();
        let main_before = state.parse("src/main.sctt").expect("main parse");
        let util_before = state.parse("src/util.sctt").expect("util parse");
        state
            .upsert(
                "src/util.sctt",
                "pub fn answer() -> Int {\n    return 7\n}\n",
            )
            .expect("edit util");
        let main_after = state.parse("src/main.sctt").expect("main parse");
        let util_after = state.parse("src/util.sctt").expect("util parse");
        assert!(Arc::ptr_eq(&main_before, &main_after));
        assert!(!Arc::ptr_eq(&util_before, &util_after));
    }

    #[test]
    fn semantic_analysis_consumes_cached_syntax_without_hir_reparsing() {
        let mut state = state();
        let main_before = state.parse("src/main.sctt").expect("main parse");
        let util_before = state.parse("src/util.sctt").expect("util parse");

        let first = state.analysis();
        assert_eq!(first.stats.syntax_parses, 0);
        assert_eq!(first.modules.len(), 2);

        state
            .upsert(
                "src/util.sctt",
                "pub fn answer() -> Int {\n    return 7\n}\n",
            )
            .expect("edit util");
        let edited = state.analysis();
        assert_eq!(edited.stats.syntax_parses, 0);

        let main_after = state.parse("src/main.sctt").expect("main parse");
        let util_after = state.parse("src/util.sctt").expect("util parse");
        assert!(Arc::ptr_eq(&main_before, &main_after));
        assert!(!Arc::ptr_eq(&util_before, &util_after));
    }

    #[test]
    fn stale_revision_requests_are_rejected() {
        let mut state = state();
        let revision = state.revision();
        let snapshot = state.snapshot_at(&revision).expect("current snapshot");
        assert_eq!(snapshot.revision, revision);
        assert!(snapshot.checked.program.is_some());
        state
            .upsert(
                "src/util.sctt",
                "pub fn answer() -> Int {\n    return 8\n}\n",
            )
            .expect("edit");
        let stale = state.snapshot_at(&revision).expect_err("stale revision");
        assert_eq!(stale.expected(), revision);
        assert_ne!(stale.actual(), revision);
    }

    #[test]
    fn body_edits_preserve_public_identity_but_change_private_code() {
        let mut state = state();
        let before = state.interface().expect("base interface");
        state
            .upsert(
                "src/util.sctt",
                "pub fn answer() -> Int {\n    return 7\n}\n",
            )
            .expect("body edit");
        let after = state.interface().expect("edited interface");
        assert_eq!(before.public_surface_hash, after.public_surface_hash);
        assert_eq!(before.modules[0].layout_hash, after.modules[0].layout_hash);
        assert_ne!(before.private_code_hash, after.private_code_hash);
    }

    #[test]
    fn cancellation_is_reported_before_a_new_query_executes() {
        let state = state();
        state.cancel();
        let result = Cancelled::catch(|| state.checked());
        assert!(matches!(result, Err(Cancelled::Local)));
    }

    #[test]
    fn path_validation_rejects_escape_and_noncanonical_paths() {
        let mut state = WorkspaceState::new();
        for path in ["", "../x.sctt", "/tmp/x.sctt", "src//x.sctt"] {
            assert!(state.upsert(path, "fn main() -> Unit {\n}\n").is_err());
        }
    }
}
