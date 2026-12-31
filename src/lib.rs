//! Library surface for integration tests. The binary target keeps its own
//! module tree in `main.rs`; this re-exports the data-layer modules so
//! `tests/` can exercise them directly.
/// The client for an OpenAI-compatible model endpoint.
pub mod ai;
pub mod api_error;
pub mod auth;
/// Consistent database snapshots, their rotation and the schedule that takes them.
pub mod backup;
pub mod db;
pub mod disk;
/// Request counts and response body bytes per route.
pub mod egress;
/// The per-board label settings: highlighted labels, their colours and the labels kept with no
/// card.
pub mod labels;
/// The built-in board layouts and their categories.
pub mod layouts;
pub mod limit;
/// Domain types shared by the DB layer, routes, and templates.
pub mod models;
mod passkey;
/// The catalog of token permissions and the presets that group them.
pub mod permissions;
/// The per-board column rules and the locked labels kept in the board config.
pub mod rules;
pub mod webhook;

pub use db::AppState;
