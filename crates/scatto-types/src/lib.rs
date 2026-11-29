//! Primitive type, control-flow and usage checking for the M1 Scatto subset.

use scatto_diagnostics::DiagnosticReport;
use scatto_hir::Analysis;

mod checker;
mod layout;
mod model;

pub use model::{
    CheckResult, CheckedBlock, CheckedExpr, CheckedExprKind, CheckedFieldInit, CheckedFunction,
    CheckedLocal, CheckedMatchArm, CheckedModule, CheckedParameter, CheckedPattern,
    CheckedPatternKind, CheckedProgram, CheckedSignature, CheckedStmt, ElseBranch, HoleBinding,
    HoleCandidate, HoleFunction, HoleObligation, TypedHole,
};

/// Checks a name-resolved M1 analysis and builds a fully typed scalar AST.
///
/// Any frontend or checking error prevents a checked program from escaping.
pub fn check(analysis: &Analysis) -> CheckResult {
    checker::check(analysis)
}

impl CheckResult {
    pub fn has_errors(&self) -> bool {
        !self.diagnostics.is_empty()
    }

    pub fn diagnostic_report(
        &self,
        revision: impl Into<String>,
    ) -> Result<DiagnosticReport, scatto_diagnostics::DiagnosticError> {
        DiagnosticReport::new(revision, self.diagnostics.clone())
    }
}
