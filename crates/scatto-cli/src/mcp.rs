use std::path::PathBuf;

use rmcp::handler::server::{router::tool::ToolRouter, wrapper::Parameters};
use rmcp::model::{Implementation, ServerCapabilities, ServerConfig};
use rmcp::{Json, ServerHandler, ServiceExt, tool, tool_handler, tool_router};
use scatto_build::{Project, context, impact, inspect, references};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::semantic;
use crate::{COMPILER_VERSION, EDITION};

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

fn default_schema_version() -> u8 {
    1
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

    fn project(&self, root: Option<&str>) -> Result<Project, String> {
        let Some(root) = root else {
            return Project::open(&self.root).map_err(|error| error.to_string());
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
        Project::open(&requested).map_err(|error| error.to_string())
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
        let checked = project.check().map_err(|error| error.to_string())?;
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
        let checked = project.check().map_err(|error| error.to_string())?;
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
        description = "Run the normal project check and return diagnostics schema v1 or v2. Does not build or execute code."
    )]
    async fn scatto_check(&self, params: Parameters<CheckInput>) -> Result<Json<Value>, String> {
        self.scatto_check_json(params).await
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for ScattoMcpServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("scatto", COMPILER_VERSION))
            .with_instructions(format!(
                "Read-only Scatto semantic tools for edition {EDITION}. The server root is fixed at startup; all queries reject stale revisions and return bounded JSON."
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
