use std::path::{Path, PathBuf};

use rmcp::handler::server::{router::tool::ToolRouter, wrapper::Parameters};
use rmcp::model::{Implementation, ServerCapabilities, ServerConfig};
use rmcp::{Json, ServerHandler, ServiceExt, tool, tool_handler, tool_router};
use scatto_build::{Project, context, impact, inspect, propose_fix, references, test_plan};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{COMPILER_VERSION, EDITION};
use crate::{audit, discovery, doctor, explain, recipes, search, semantic};

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
pub struct ContextInput {
    /// Optional project root. It must resolve to the server's project root.
    #[serde(default)]
    pub root: Option<String>,
    #[serde(default)]
    pub revision: Option<String>,
    #[serde(default)]
    pub page: Option<String>,
    #[serde(default)]
    pub limit: Option<u16>,
    #[serde(default)]
    pub compact: bool,
}

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
pub struct SymbolInput {
    /// Canonical symbol ID or an unambiguous MODULE.SYMBOL query.
    pub symbol: String,
    #[serde(default)]
    pub root: Option<String>,
    #[serde(default)]
    pub revision: Option<String>,
    #[serde(default)]
    pub page: Option<String>,
    #[serde(default)]
    pub limit: Option<u16>,
}

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
pub struct HoleInput {
    /// Public hole ID in module#ordinal form.
    pub hole: String,
    #[serde(default)]
    pub root: Option<String>,
    #[serde(default)]
    pub revision: Option<String>,
    #[serde(default)]
    pub page: Option<String>,
    #[serde(default)]
    pub limit: Option<u16>,
}

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
pub struct CheckInput {
    #[serde(default)]
    pub root: Option<String>,
    #[serde(default)]
    pub revision: Option<String>,
    #[serde(default = "default_schema_version")]
    pub schema_version: u8,
}

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
pub struct TestPlanInput {
    #[serde(default)]
    pub changed: Vec<String>,
    #[serde(default)]
    pub root: Option<String>,
    #[serde(default)]
    pub revision: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
pub struct FixInput {
    #[serde(default)]
    pub root: Option<String>,
    #[serde(default)]
    pub revision: Option<String>,
}

fn default_schema_version() -> u8 {
    1
}

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
pub struct SearchInput {
    /// Task, command, API or diagnostic terms, at most 4096 UTF-8 bytes.
    pub query: String,
    /// Optional project root. It must resolve to the server's project root.
    #[serde(default)]
    pub root: Option<String>,
    #[serde(default)]
    pub limit: Option<u8>,
    #[serde(default)]
    pub revision: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
pub struct AskInput {
    /// Local question, at most 4096 UTF-8 bytes.
    pub query: String,
    /// Optional project root. It must resolve to the server's project root.
    #[serde(default)]
    pub root: Option<String>,
    /// Optional checked project revision. A stale revision is rejected.
    #[serde(default)]
    pub revision: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
pub struct RecipeInput {
    /// Task to search for. Provide either query or id.
    pub query: Option<String>,
    /// Exact bundled recipe ID. Provide either query or id.
    pub id: Option<String>,
    /// Maximum search results (default 10, maximum 50). Search only.
    pub limit: Option<u8>,
    /// Optional project root. It must resolve to the server's startup project.
    pub root: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
pub struct ExplainInput {
    /// One canonical diagnostic code: uppercase E followed by four ASCII digits.
    pub code: String,
}

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum CommandPath {
    Segments(Vec<String>),
    Line(String),
}

impl CommandPath {
    fn segments(&self) -> Vec<String> {
        match self {
            Self::Segments(segments) => segments.clone(),
            Self::Line(line) => line.split(' ').map(ToOwned::to_owned).collect(),
        }
    }
}

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
pub struct SchemaInput {
    /// Command path as path segments or the equivalent space-delimited CLI form.
    pub command: CommandPath,
}

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
pub struct DoctorInput {
    /// Optional project root. It must resolve to the server's project root.
    #[serde(default)]
    pub root: Option<String>,
    /// Accepted for CLI flag parity; schema-v1 JSON always includes full evidence.
    #[serde(default)]
    pub verbose: bool,
}

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
pub struct AuditInput {
    /// Optional project root. It must resolve to the server's project root.
    #[serde(default)]
    pub root: Option<String>,
    #[serde(default)]
    pub strict: bool,
}

#[derive(Debug, Clone)]
pub struct ScattoMcpServer {
    root: PathBuf,
    tool_router: ToolRouter<Self>,
}

impl ScattoMcpServer {
    pub fn new(root: PathBuf) -> Result<Self, String> {
        let root = std::fs::canonicalize(&root)
            .map_err(|error| format!("cannot resolve MCP root {}: {error}", root.display()))?;
        Project::open(&root).map_err(|error| error.to_string())?;
        Ok(Self {
            root,
            tool_router: Self::tool_router(),
        })
    }

    fn root(&self, root: Option<&str>) -> Result<&Path, String> {
        let Some(root) = root else {
            return Ok(&self.root);
        };
        let requested = std::fs::canonicalize(root)
            .map_err(|error| format!("cannot resolve MCP root `{root}`: {error}"))?;
        if requested != self.root {
            return Err(format!(
                "MCP root `{}` is outside the server scope `{}`",
                requested.display(),
                self.root.display()
            ));
        }
        Ok(&self.root)
    }

    fn project(&self, root: Option<&str>) -> Result<Project, String> {
        let root = self.root(root)?;
        Project::open(root).map_err(|error| error.to_string())
    }

    async fn scatto_context_json(
        &self,
        params: Parameters<ContextInput>,
    ) -> Result<Json<Value>, String> {
        let params = params.0;
        let project = self.project(params.root.as_deref())?;
        let report = context(&project).map_err(|error| error.to_string())?;
        let json = semantic::context_json(
            report,
            params.compact,
            params.revision.as_deref(),
            params.page.as_deref(),
            semantic_limit(params.limit)?,
        )?;
        parse_json(json, "context")
    }

    async fn scatto_inspect_json(
        &self,
        params: Parameters<SymbolInput>,
    ) -> Result<Json<Value>, String> {
        let params = params.0;
        let project = self.project(params.root.as_deref())?;
        let report = inspect(&project, &params.symbol).map_err(|error| error.to_string())?;
        let json = semantic::inspect_json(
            report,
            params.revision.as_deref(),
            params.page.as_deref(),
            semantic_limit(params.limit)?,
        )?;
        parse_json(json, "inspect")
    }

    async fn scatto_references_json(
        &self,
        params: Parameters<SymbolInput>,
    ) -> Result<Json<Value>, String> {
        let params = params.0;
        let project = self.project(params.root.as_deref())?;
        let report = references(&project, &params.symbol).map_err(|error| error.to_string())?;
        let json = semantic::references_json(
            report,
            params.revision.as_deref(),
            params.page.as_deref(),
            semantic_limit(params.limit)?,
        )?;
        parse_json(json, "references")
    }

    async fn scatto_impact_json(
        &self,
        params: Parameters<SymbolInput>,
    ) -> Result<Json<Value>, String> {
        let params = params.0;
        let project = self.project(params.root.as_deref())?;
        let report = impact(&project, &params.symbol).map_err(|error| error.to_string())?;
        let json = semantic::impact_json(
            report,
            params.revision.as_deref(),
            params.page.as_deref(),
            semantic_limit(params.limit)?,
        )?;
        parse_json(json, "impact")
    }

    async fn scatto_inspect_hole_json(
        &self,
        params: Parameters<HoleInput>,
    ) -> Result<Json<Value>, String> {
        let params = params.0;
        let project = self.project(params.root.as_deref())?;
        let checked = project
            .check_read_only()
            .map_err(|error| error.to_string())?;
        let json = semantic::inspect_hole_json(
            &checked,
            &params.hole,
            params.revision.as_deref(),
            params.page.as_deref(),
            semantic_limit(params.limit)?,
        )?;
        parse_json(json, "inspect-hole")
    }

    async fn scatto_check_json(
        &self,
        params: Parameters<CheckInput>,
    ) -> Result<Json<Value>, String> {
        let params = params.0;
        let project = self.project(params.root.as_deref())?;
        let checked = project
            .check_read_only()
            .map_err(|error| error.to_string())?;
        if let Some(expected) = params.revision.as_deref()
            && expected != checked.revision()
        {
            return Err(format!(
                "stale revision: expected {expected}, current {}",
                checked.revision()
            ));
        }
        let json = match params.schema_version {
            1 => checked
                .report()
                .to_json()
                .map_err(|error| format!("cannot serialize diagnostics: {error}"))?,
            2 => semantic::check_v2_json(&checked)
                .map_err(|error| format!("cannot serialize diagnostics: {error}"))?,
            version => {
                return Err(format!("unsupported diagnostic schema version `{version}`"));
            }
        };
        parse_json(json, "check")
    }

    async fn scatto_propose_fix_json(
        &self,
        params: Parameters<FixInput>,
    ) -> Result<Json<Value>, String> {
        let params = params.0;
        let project = self.project(params.root.as_deref())?;
        let report = propose_fix(&project).map_err(|error| error.to_string())?;
        if let Some(expected) = params.revision.as_deref()
            && expected != report.revision
        {
            return Err(format!(
                "stale revision: expected {expected}, current {}",
                report.revision
            ));
        }
        bounded_json(&report, "proposed fixes")
    }

    async fn scatto_test_plan_json(
        &self,
        params: Parameters<TestPlanInput>,
    ) -> Result<Json<Value>, String> {
        let params = params.0;
        let project = self.project(params.root.as_deref())?;
        let report = test_plan(&project, &params.changed).map_err(|error| error.to_string())?;
        if let Some(expected) = params.revision.as_deref()
            && expected != report.revision
        {
            return Err(format!(
                "stale revision: expected {expected}, current {}",
                report.revision
            ));
        }
        bounded_json(&report, "test plan")
    }

    async fn scatto_search_json(
        &self,
        params: Parameters<SearchInput>,
    ) -> Result<Json<Value>, String> {
        let params = params.0;
        let query = discovery::parse_query(&params.query)?;
        let limit = params.limit.unwrap_or(10);
        if !(1..=discovery::MAX_LIMIT).contains(&limit) {
            return Err(format!(
                "limit must be between 1 and {}",
                discovery::MAX_LIMIT
            ));
        }
        let root = self.root(params.root.as_deref())?;
        let report = search::retrieve_at(&query, usize::from(limit), Some(root))?;
        check_retrieval_revision(params.revision.as_deref(), report.revision())?;
        parse_json(report.into_bounded_json()?, "search")
    }

    async fn scatto_ask_json(&self, params: Parameters<AskInput>) -> Result<Json<Value>, String> {
        let params = params.0;
        let query = discovery::parse_query(&params.query)?;
        let root = self.root(params.root.as_deref())?;
        let report = search::retrieve_ask_at(&query, root)?;
        check_retrieval_revision(params.revision.as_deref(), report.revision())?;
        search::bounded_ask_answer(report).map(Json)
    }

    async fn scatto_explain_json(
        &self,
        params: Parameters<ExplainInput>,
    ) -> Result<Json<Value>, String> {
        let value = explain::value(&params.0.code).map_err(|error| error.to_string())?;
        Ok(Json(value))
    }

    async fn scatto_schema_json(
        &self,
        params: Parameters<SchemaInput>,
    ) -> Result<Json<Value>, String> {
        let command = params.0.command.segments();
        let value = discovery::schema_json(&command).map_err(|error| error.to_string())?;
        Ok(Json(value))
    }

    async fn scatto_doctor_json(
        &self,
        params: Parameters<DoctorInput>,
    ) -> Result<Json<Value>, String> {
        let params = params.0;
        let root = self.root(params.root.as_deref())?;
        let _verbose = params.verbose;
        Ok(Json(doctor::inspect_json(Some(root))))
    }

    async fn scatto_audit_json(
        &self,
        params: Parameters<AuditInput>,
    ) -> Result<Json<Value>, String> {
        let params = params.0;
        let project = self.project(params.root.as_deref())?;
        Ok(Json(audit::inspect_json(
            project.root(),
            project.manifest(),
            params.strict,
        )))
    }
}

fn check_retrieval_revision(expected: Option<&str>, current: Option<&str>) -> Result<(), String> {
    if let Some(expected) = expected
        && current != Some(expected)
    {
        return Err(format!(
            "stale revision: expected {expected}, current {}",
            current.unwrap_or("unavailable")
        ));
    }
    Ok(())
}

fn semantic_limit(limit: Option<u16>) -> Result<usize, String> {
    let limit = usize::from(limit.unwrap_or(200));
    if (1..=semantic::MAX_SEMANTIC_ITEMS).contains(&limit) {
        Ok(limit)
    } else {
        Err(format!(
            "limit must be between 1 and {}",
            semantic::MAX_SEMANTIC_ITEMS
        ))
    }
}

fn parse_json(json: String, tool: &str) -> Result<Json<Value>, String> {
    let value: Value = serde_json::from_str(&json)
        .map_err(|error| format!("{tool} produced invalid JSON: {error}"))?;
    Ok(Json(value))
}

fn bounded_json<T: Serialize + Clone>(report: &T, tool: &str) -> Result<Json<Value>, String> {
    let json = serde_json::to_string(report)
        .map_err(|error| format!("cannot serialize {tool}: {error}"))?;
    if json.len() <= semantic::MAX_SEMANTIC_BYTES {
        return parse_json(json, tool);
    }
    let mut value = serde_json::to_value(report)
        .map_err(|error| format!("cannot serialize {tool}: {error}"))?;
    let has_items = ["tests", "edits", "diagnostics", "reasons"]
        .iter()
        .any(|key| value.get(*key).is_some());
    if !has_items {
        return Err(format!(
            "{tool} exceeds the {}-byte response limit",
            semantic::MAX_SEMANTIC_BYTES
        ));
    }
    for key in ["tests", "edits", "diagnostics", "reasons"] {
        if let Some(items) = value.get_mut(key).and_then(Value::as_array_mut) {
            items.clear();
        }
    }
    value["truncated"] = Value::Bool(true);
    let json = serde_json::to_string(&value)
        .map_err(|error| format!("cannot serialize truncated {tool}: {error}"))?;
    if json.len() > semantic::MAX_SEMANTIC_BYTES {
        return Err(format!(
            "truncated {tool} still exceeds the {}-byte response limit",
            semantic::MAX_SEMANTIC_BYTES
        ));
    }
    parse_json(json, tool)
}

#[tool_router(router = tool_router)]
impl ScattoMcpServer {
    #[tool(
        name = "scatto_context",
        description = "Return the checked project context, public signatures, effects, dependencies and unresolved issues. Read-only."
    )]
    async fn scatto_context(
        &self,
        params: Parameters<ContextInput>,
    ) -> Result<Json<Value>, String> {
        self.scatto_context_json(params).await
    }

    #[tool(
        name = "scatto_inspect",
        description = "Inspect one checked source symbol, its signature, docs, fields/variants and direct references. Read-only."
    )]
    async fn scatto_inspect(&self, params: Parameters<SymbolInput>) -> Result<Json<Value>, String> {
        self.scatto_inspect_json(params).await
    }

    #[tool(
        name = "scatto_references",
        description = "List checked source references to one symbol. Read-only."
    )]
    async fn scatto_references(
        &self,
        params: Parameters<SymbolInput>,
    ) -> Result<Json<Value>, String> {
        self.scatto_references_json(params).await
    }

    #[tool(
        name = "scatto_impact",
        description = "List direct and transitive source dependents of one symbol. Read-only."
    )]
    async fn scatto_impact(&self, params: Parameters<SymbolInput>) -> Result<Json<Value>, String> {
        self.scatto_impact_json(params).await
    }

    #[tool(
        name = "scatto_inspect_hole",
        description = "Inspect one typed hole, its checked bindings, obligations and exact-type candidates. Read-only."
    )]
    async fn scatto_inspect_hole(
        &self,
        params: Parameters<HoleInput>,
    ) -> Result<Json<Value>, String> {
        self.scatto_inspect_hole_json(params).await
    }

    #[tool(
        name = "scatto_check",
        description = "Check the project without building or executing it and return diagnostics schema v1 or v2. Read-only."
    )]
    async fn scatto_check(&self, params: Parameters<CheckInput>) -> Result<Json<Value>, String> {
        self.scatto_check_json(params).await
    }

    #[tool(
        name = "scatto_propose_fix",
        description = "Propose only compiler-marked safe text edits. Dry-run: never applies source changes."
    )]
    async fn scatto_propose_fix(
        &self,
        params: Parameters<FixInput>,
    ) -> Result<Json<Value>, String> {
        self.scatto_propose_fix_json(params).await
    }

    #[tool(
        name = "scatto_test_plan",
        description = "Select affected tests from explicit changed paths without executing tests."
    )]
    async fn scatto_test_plan(
        &self,
        params: Parameters<TestPlanInput>,
    ) -> Result<Json<Value>, String> {
        self.scatto_test_plan_json(params).await
    }

    #[tool(
        name = "scatto_search",
        description = "Search live CLI commands, checked project and dependency public APIs/docs, diagnostics and bundled verified recipes. Read-only: never executes matches."
    )]
    async fn scatto_search(&self, params: Parameters<SearchInput>) -> Result<Json<Value>, String> {
        self.scatto_search_json(params).await
    }

    #[tool(
        name = "scatto_ask",
        description = "Answer from up to five local command, API, diagnostic and verified recipe matches using the CLI ask template. Read-only retrieval; never calls a model or executes matches."
    )]
    async fn scatto_ask(&self, params: Parameters<AskInput>) -> Result<Json<Value>, String> {
        self.scatto_ask_json(params).await
    }

    #[tool(
        name = "scatto_recipe",
        description = "Search bundled verified recipes by query, or show source and verification by exact id. Read-only catalog; examples are never executed."
    )]
    async fn scatto_recipe(&self, params: Parameters<RecipeInput>) -> Result<Json<Value>, String> {
        let params = params.0;
        let request = match (params.query.as_deref(), params.id.as_deref(), params.limit) {
            (Some(query), None, limit) => recipes::Request::Search {
                query,
                limit: limit.unwrap_or(10),
            },
            (None, Some(id), None) => recipes::Request::Show { id },
            (None, Some(_), Some(_)) => return Err("limit is only available with query".into()),
            _ => return Err("provide exactly one of query or id".into()),
        };
        self.root(params.root.as_deref())?;
        recipes::report(request)
            .map(Json)
            .map_err(|error| error.to_string())
    }

    #[tool(
        name = "scatto_explain",
        description = "Explain one canonical E#### diagnostic code from the shared registry. Read-only."
    )]
    async fn scatto_explain(
        &self,
        params: Parameters<ExplainInput>,
    ) -> Result<Json<Value>, String> {
        self.scatto_explain_json(params).await
    }

    #[tool(
        name = "scatto_schema",
        description = "Return the live CLI command schema, usage, arguments and side effects. Read-only."
    )]
    async fn scatto_schema(&self, params: Parameters<SchemaInput>) -> Result<Json<Value>, String> {
        self.scatto_schema_json(params).await
    }

    #[tool(
        name = "scatto_doctor",
        description = "Return the local schema-v1 doctor report with toolchain, cache and project checks. Read-only: never executes SDKs, project code, package managers or repairs."
    )]
    async fn scatto_doctor(&self, params: Parameters<DoctorInput>) -> Result<Json<Value>, String> {
        self.scatto_doctor_json(params).await
    }

    #[tool(
        name = "scatto_audit",
        description = "Return the local offline schema-v1 audit report with findings and incomplete coverage. Read-only: never repairs, fetches or writes."
    )]
    async fn scatto_audit(&self, params: Parameters<AuditInput>) -> Result<Json<Value>, String> {
        self.scatto_audit_json(params).await
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for ScattoMcpServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("scatto", COMPILER_VERSION))
            .with_instructions(format!(
                "Read-only Scatto semantic, search, ask, recipe, explanation, command-schema, doctor and audit tools for edition {EDITION}. The server root is fixed at startup; queries reject stale revisions and responses use bounded JSON."
            ))
    }
}

pub fn run_stdio() -> Result<(), String> {
    let root = std::env::current_dir()
        .map_err(|error| format!("cannot read the current directory: {error}"))?;
    let server = ScattoMcpServer::new(root)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("cannot start the MCP runtime: {error}"))?;
    runtime.block_on(async {
        let service = server
            .serve(rmcp::transport::stdio())
            .await
            .map_err(|error| format!("cannot start MCP stdio server: {error}"))?;
        service
            .waiting()
            .await
            .map_err(|error| format!("MCP stdio server failed: {error}"))?;
        Ok(())
    })
}
