//! yap's core: what is stored, how variables resolve, how a request goes out
//! and what came back.
//!
//! The front-ends live elsewhere — `src/main.rs` and `src/cli.rs` for the
//! command line, `ui` for the terminal UI. Everything reachable from here is
//! testable without a terminal and, apart from `engine::send`, without a
//! network: `engine::prepare` turns a stored request plus an environment into
//! the exact URL, headers and body that will go out, and `engine::send` is the
//! only function that touches a socket.

pub mod debug_log;
pub mod engine;
pub mod fmt;
pub mod history;
pub mod http_file;
pub mod import;
pub mod model;
pub mod output;
pub mod script;
pub mod store;
pub mod template;
pub mod ui;
pub mod workspace;

/// Human-readable version label, including the short git commit hash when built
/// from a git checkout (e.g. `0.1.0 (8c75531)`).
pub const VERSION_LABEL: &str = env!("YAP_VERSION_LABEL");
