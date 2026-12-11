//! Core domain models, traits, and interfaces for vector-obsidian-server.
//!
//! This crate contains all contracts (data models, repository traits, service traits)
//! that define the system's boundaries. Implementation crates depend on this.

#![warn(missing_docs)]
#![warn(rustdoc::missing_crate_level_docs)]

pub mod config;
pub mod error;
pub mod models;
pub mod repositories;
pub mod services;
pub mod auth;
pub mod search;

pub use config::Config;
pub use error::{Error, Result};
pub use models::*;
pub use repositories::*;
pub use services::*;
pub use auth::*;
pub use search::*;