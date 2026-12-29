//! Metadata inventory is pure; the separate Unix reader accepts an already
//! open file for physical evidence. Neither makes policy or edit decisions.
mod bindings;
pub mod inventory;
mod iso;
pub mod languages;
pub mod model;
#[cfg(unix)]
pub mod reader;

#[cfg(unix)]
pub mod policy;
pub mod preservation;
