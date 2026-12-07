//! Integration tests for `reinforce-core`.
//!
//! All test modules live in this single test binary so Cargo links the large
//! dependency graph once instead of once per test file.

mod access;
mod catalog;
mod mcp_support;
mod proposal;
mod publish_review;
mod quiz;
mod revise;
mod storage;
mod study_sync;
mod subject_groups;
mod temp_ref_literals;
mod validation;
mod write_engine;
