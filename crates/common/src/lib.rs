//! Code shared by every SkyFare service: configuration, telemetry, HTTP helpers,
//! ID generation, shard routing, authentication and event definitions.
pub mod auth;
pub mod config;
pub mod db;
pub mod error;
pub mod events;
pub mod http;
pub mod ids;
pub mod shard;
pub mod telemetry;

pub use error::{AppError, AppResult};
