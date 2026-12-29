//! Pure envelope checks. A match is neither authorization nor a ledger lookup.

use serde::Deserialize;

pub mod broker;
#[cfg(target_os = "linux")]
pub mod ipc;
#[cfg(target_os = "linux")]
pub mod pair;
pub mod safety;
#[cfg(target_os = "linux")]
pub mod supervisor;
#[cfg(target_os = "linux")]
pub mod transport;
#[cfg(target_os = "linux")]
pub mod witness;

// Transition model only; not linked into the disabled executable.
#[cfg(test)]
mod coordinator;

/// The independently expected binding for one scheduled delivery.
pub struct Expected<'a> {
    pub run: &'a str,
    pub case: &'a str,
    pub manifest: &'a str,
    pub epoch: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Inspection<'a> {
    kind: &'a str,
    run: &'a str,
    case: &'a str,
    manifest: &'a str,
    epoch: u32,
}

#[must_use]
pub fn lower_hex(value: &str, width: usize) -> bool {
    value.len() == width
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[must_use]
pub fn matches_inspection(
    bytes: &[u8],
    has_user_headers: bool,
    expected: Option<&Expected<'_>>,
) -> bool {
    let Some(binding) = expected else {
        return false;
    };
    // Serde structs also accept positional arrays. Require the JSON object form.
    if has_user_headers || bytes.len() > 1024 || !bytes.trim_ascii_start().starts_with(b"{") {
        return false;
    }
    let Ok(msg) = serde_json::from_slice::<Inspection<'_>>(bytes) else {
        return false;
    };
    msg.kind == "inspect_v1"
        && lower_hex(msg.run, 32)
        && msg.run == binding.run
        && lower_hex(msg.case, 32)
        && msg.case == binding.case
        && lower_hex(msg.manifest, 64)
        && msg.manifest == binding.manifest
        && msg.epoch != 0
        && msg.epoch == binding.epoch
}
