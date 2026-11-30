//! Machine-readable check results.
//!
//! Everything a caller needs to fix the workspace in one pass: file-relative
//! diagnostics, warnings, and counts that have no core validation rule.

use std::collections::BTreeMap;

use serde::Serialize;

/// One problem, located at a user file and a JSON-ish field path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Diagnostic {
    /// Workspace-relative path (forward slashes), or `null` for command errors.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// Field path inside the entity, e.g. `blocks[0].resource_id`; empty for
    /// whole-file problems such as TOML syntax errors.
    pub field: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
    pub message: String,
}

impl Diagnostic {
    pub fn error(
        file: Option<String>,
        field: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            file,
            field: field.into(),
            rule: None,
            message: message.into(),
        }
    }

    pub fn warning(
        file: Option<String>,
        field: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self::error(file, field, message)
    }

    pub fn with_rule(mut self, rule: impl Into<String>) -> Self {
        self.rule = Some(rule.into());
        self
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct AssetStats {
    /// Resources whose bytes travel in the bundle.
    pub uploaded: usize,
    /// Resources that are registered by hash only (`upload = false`).
    pub metadata_only: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unreferenced: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExamSetStats {
    pub key: String,
    pub expected: Option<u32>,
    pub actual: usize,
}

/// Counts that describe the workspace but are not hard validation rules.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Stats {
    pub operations: usize,
    pub entities: BTreeMap<String, usize>,
    pub unsure_markers: BTreeMap<String, usize>,
    pub answer_sources: BTreeMap<String, usize>,
    pub exam_sets: Vec<ExamSetStats>,
    pub assets: AssetStats,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct CheckReport {
    pub errors: Vec<Diagnostic>,
    pub warnings: Vec<Diagnostic>,
    pub stats: Stats,
}

impl CheckReport {
    pub fn is_ok(&self) -> bool {
        self.errors.is_empty()
    }
}
