//! HTTP API: database setup, domain modules, auth, routes.

pub mod attachments;
pub mod auth;
pub mod db;
pub mod error;
pub mod handlers;
pub mod paths;
pub mod projects;
pub mod routes;
pub mod search;
pub mod specs;
pub mod state;
pub mod tasks;
pub mod tokens;

pub use routes::create_router;
pub use state::AppState;
