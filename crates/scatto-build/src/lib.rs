//! Project discovery, checking, native build orchestration and execution.

mod error;
mod project;
mod runtime;

pub use error::{BuildError, ProjectError};
pub use project::{
    ARTIFACT_RELATIVE_PATH, BuildOptions, BuildOutput, BuildProfile, CheckOutput, Project,
    RunOutput,
};
pub use runtime::{RuntimeArchiveError, resolve_runtime_archive};
