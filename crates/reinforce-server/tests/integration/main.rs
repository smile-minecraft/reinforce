//! Integration tests for `reinforce-server`.
//!
//! All test modules live in this single test binary so Cargo links the large
//! dependency graph once instead of once per test file. Shared helpers stay in
//! `tests/fixtures/`, which is not a test target.

mod api;
mod bundle_schema;
mod export;
mod import;
mod mcp;
mod mcp_tools;
mod oauth;
mod proposal_operations;
mod rbac;
mod review_policy;
mod site_name;
mod sync;
mod sync_e2e;
mod visibility;
mod writes;
