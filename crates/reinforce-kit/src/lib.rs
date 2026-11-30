//! Offline authoring toolkit for Reinforce workspaces.
//!
//! A *workspace* is a directory of TOML entity files plus the assets they point
//! at. `reinforce-kit check` compiles the workspace into the standard bundle
//! operations and validates them with `reinforce-core`; `reinforce-kit build`
//! writes a bundle that `reinforce import` accepts.
//!
//! The crate is deliberately free of HTTP, async runtimes, Typst and the
//! server: it only depends on the pure domain layer and lightweight parsers.
//!
//! Besides workspaces, the CLI manages an isolated *root* directory (models,
//! engines, caches and workspaces on one drive), cleans its disposable parts
//! and reports which parsing engines the local machine could run.

pub mod assets;
pub mod bundle;
pub mod check;
pub mod cli;
pub mod compile;
pub mod config;
pub mod doctor;
pub mod error;
pub mod gc;
pub mod id;
pub mod manifest;
pub mod platform;
pub mod report;
pub mod root;
pub mod schema;
pub mod workspace;

pub use error::{Error, Result};
