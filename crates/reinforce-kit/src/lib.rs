//! Offline authoring toolkit for Reinforce workspaces.
//!
//! A *workspace* is a directory of TOML entity files plus the assets they point
//! at. `reinforce-kit check` compiles the workspace into the standard bundle
//! operations and validates them with `reinforce-core`; `reinforce-kit build`
//! writes a bundle that `reinforce import` accepts.
//!
//! The crate is deliberately free of HTTP, async runtimes, Typst and the
//! server: it only depends on the pure domain layer and lightweight parsers.

pub mod assets;
pub mod bundle;
pub mod check;
pub mod cli;
pub mod compile;
pub mod error;
pub mod id;
pub mod manifest;
pub mod report;
pub mod schema;
pub mod workspace;

pub use error::{Error, Result};
