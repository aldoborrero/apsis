use std::ffi::OsString;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use apsis_engine::{Profile, validate_rules};

use crate::Error;

// Keep OS strings until we can report a non-UTF-8 path as input/profile, not panic.
pub(super) enum Mode {
    Inspect,
    Inventory,
    Plan(PathBuf, String),
}
type Arguments = (PathBuf, Mode);

pub(super) fn arguments(
    command: Option<&str>,
    mut args: impl Iterator<Item = OsString>,
) -> Result<Arguments, Error> {
    let planning = match command {
        Some("inspect") => false,
        Some("plan") => true,
        _ => return Err(Error::Usage),
    };
    let mut config = None;
    let mut name = None;
    let mut inventory = false;
    let media = loop {
        let token = args.next().ok_or(Error::Usage)?;
        match token.to_str() {
            Some("--inventory-v1") if !planning && !inventory => inventory = true,
            Some("--config") if planning && config.is_none() => {
                config = Some(PathBuf::from(args.next().ok_or(Error::Usage)?));
            }
            Some("--profile") if planning && name.is_none() => {
                let value = args.next().ok_or(Error::Usage)?;
                if value.is_empty() {
                    return Err(Error::Usage);
                }
                name = Some(value.into_string().map_err(|_| Error::Usage)?);
            }
            Some("--") => break args.next().ok_or(Error::Usage)?,
            _ if token != "-" && token.as_encoded_bytes().starts_with(b"-") => {
                return Err(Error::Usage);
            }
            _ => break token,
        }
    };
    if args.next().is_some() {
        return Err(Error::Usage);
    }
    let selected = if planning {
        Mode::Plan(config.ok_or(Error::Usage)?, name.ok_or(Error::Usage)?)
    } else if inventory {
        Mode::Inventory
    } else {
        Mode::Inspect
    };
    Ok((media.into(), selected))
}

pub(super) fn local(path: &Path) -> bool {
    let Some(s) = path.to_str() else {
        return false;
    };
    // Reject URI schemes even when the scheme looks like a valid Unix filename.
    let uri = s.split_once(':').is_some_and(|(scheme, _)| {
        scheme
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphabetic)
            && scheme
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'-' | b'.'))
    });
    !s.is_empty() && s != "-" && !uri
}

fn regular(path: &Path) -> std::io::Result<File> {
    // Check type before open: a FIFO with no writer must never block the CLI.
    if !fs::metadata(path)?.is_file() {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    File::open(path)
}

pub(super) fn media(path: &Path) -> Result<(String, i64), Error> {
    if !local(path) {
        return Err(Error::Input);
    }
    let resolved = path.canonicalize().map_err(|_| Error::Input)?;
    let file = regular(&resolved).map_err(|_| Error::Input)?;
    let len = file.metadata().map_err(|_| Error::Input)?.len();
    Ok((
        resolved
            .into_os_string()
            .into_string()
            .map_err(|_| Error::Input)?,
        i64::try_from(len).map_err(|_| Error::Input)?,
    ))
}

#[cfg(target_os = "linux")]
pub(super) fn policy(
    mut args: impl Iterator<Item = OsString>,
) -> Result<(apsis_engine::media::policy::Policy, Option<PathBuf>), Error> {
    use apsis_engine::media::policy::{MAX_BYTES, select};
    use std::os::unix::fs::OpenOptionsExt;
    let mut config = None;
    let mut library = None;
    let path = loop {
        let Some(token) = args.next() else { break None };
        match token.to_str() {
            Some("--config") if config.is_none() => {
                config = Some(PathBuf::from(args.next().ok_or(Error::Usage)?));
            }
            Some("--library") if library.is_none() => {
                library = Some(
                    args.next()
                        .ok_or(Error::Usage)?
                        .into_string()
                        .map_err(|_| Error::Usage)?,
                );
            }
            Some("--") => break Some(PathBuf::from(args.next().ok_or(Error::Usage)?)),
            _ if token.as_encoded_bytes().starts_with(b"-") => return Err(Error::Usage),
            _ => break Some(PathBuf::from(token)),
        }
    };
    if args.next().is_some() {
        return Err(Error::Usage);
    }
    let config = config.ok_or(Error::Usage)?;
    let library = library.ok_or(Error::Usage)?;
    if !local(&config) || !config.metadata().is_ok_and(|m| m.is_file()) {
        return Err(Error::Policy("policy_input"));
    }
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(config)
        .map_err(|_| Error::Policy("policy_input"))?;
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err(Error::Policy("policy_input"));
    }
    let mut text = String::new();
    file.take(MAX_BYTES as u64 + 1)
        .read_to_string(&mut text)
        .map_err(|_| Error::Policy("policy_input"))?;
    Ok((select(&text, &library).map_err(Error::Policy)?, path))
}

pub(super) fn profile(path: &Path, name: &str) -> Result<Profile, Error> {
    const MAX: u64 = 1 << 20;
    if !local(path) {
        return Err(Error::Profile);
    }
    let file = regular(path).map_err(|_| Error::Profile)?;
    let mut text = String::new();
    file.take(MAX + 1)
        .read_to_string(&mut text)
        .map_err(|_| Error::Profile)?;
    if text.len() as u64 > MAX {
        return Err(Error::Profile);
    }
    let mut root: toml::Table = text.parse().map_err(|_| Error::Profile)?;
    if root
        .keys()
        .any(|k| !matches!(k.as_str(), "library" | "reconcile" | "profiles"))
    {
        return Err(Error::Profile);
    }
    let profile: Profile = root
        .get_mut("profiles")
        .and_then(toml::Value::as_table_mut)
        .and_then(|table| table.remove(name))
        .filter(toml::Value::is_table)
        .ok_or(Error::Profile)?
        .try_into()
        .map_err(|_| Error::Profile)?;
    validate_rules(&profile, &profile.rules).map_err(|_| Error::Profile)?;
    Ok(profile)
}
