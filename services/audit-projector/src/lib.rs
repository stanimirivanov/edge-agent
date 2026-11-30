//! Projector-owned Research persistence and local internal queries; no owner-table access.
#![forbid(unsafe_code)]
pub mod account;
mod account_socket;
pub mod error;
pub mod evaluation;
mod evaluation_socket;
mod explanation_authority;
pub mod http;
pub mod runtime;
pub mod store;
