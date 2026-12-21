//! Read-only Matroska metadata contracts, independent of the legacy planner.

pub(crate) mod bindings;
pub mod coverage;
pub mod execution;
pub mod inventory;
mod iso;
pub(crate) use iso::canonical_base;
pub mod languages;
pub mod model;
pub mod policy;
pub mod preservation;
#[cfg(unix)]
pub mod validation;
