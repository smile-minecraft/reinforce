//! Offline authoring toolkit for Reinforce workspaces.
//!
//! A *workspace* is a directory of TOML entity files plus the assets they point
//! at. `reinforce-kit check` compiles the workspace into the standard bundle
//! operations and validates them with `reinforce-core`; `reinforce-kit build`
//! writes a bundle that `reinforce import` accepts.
//!
//! The crate depends on the pure domain layer and lightweight parsers only; it
//! never links the server, the export pipeline or an async runtime. The
//! blocking HTTP client in [`remote`] is used only by `push`.
//!
//! Besides workspaces, the CLI manages an isolated *root* directory (models,
//! engines, caches and workspaces on one drive), cleans its disposable parts
//! and reports which parsing engines the local machine could run.

pub mod archive;
pub mod assets;
pub mod authoring;
pub mod bundle;
pub mod check;
pub mod cli;
pub mod cli_authoring;
pub mod cli_parse;
pub mod cli_push;
pub mod cli_tikz;
pub mod compile;
pub mod config;
pub mod doctor;
pub mod document;
pub mod engine;
pub mod error;
pub mod fetch;
pub mod gc;
pub mod id;
pub mod lock;
pub mod manifest;
pub mod parse;
pub mod pdf_svg;
pub mod platform;
pub mod push;
pub mod python;
pub mod relocate;
pub mod remote;
pub mod report;
pub mod root;
pub mod runner;
pub mod sandbox;
pub mod schema;
pub mod secret;
pub mod svg;
pub mod sync_state;
pub mod tikz;
pub mod tool;
pub mod workspace;

pub use error::{Error, Result};
