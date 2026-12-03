//! Library side of the `meshforge` CLI: loaders, the CPU preview renderer,
//! OBJ writer and API docs, shared by the `meshforge` binary and
//! `meshforge-mcp`. Not a stable API (publish = false).
#![forbid(unsafe_code)]

use serde_json::Value;

pub mod apidoc;
pub mod b64;
pub mod commands;
pub mod error;
pub mod face;
pub mod hair;
pub mod hair_cov;
pub mod hair_cov_cli;
pub mod hair_render;
pub mod hints;
pub mod inspect;
pub mod limits;
pub mod load;
pub mod objwrite;
pub mod render;
pub mod run;
pub mod session_file;
pub mod weights;

/// Result of a subcommand: JSON (default for agents), or text.
pub struct Out {
    pub json: Value,
    pub text: String,
}
