use std::{borrow::Borrow, collections::BTreeMap};

use serde::{Deserialize, de::DeserializeOwned};
use toml::{Table, Value};

use super::{ErrorCode, StructureError, model::Document};

// Only the bounded input decoder handles TOML values. No action, predicate,
// template or resolved model carries a free-form map across this boundary.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Body {
    libraries: Table,
    profiles: Table,
    #[serde(default)]
    templates: Table,
    #[serde(default)]
    rules: Table,
    #[serde(default)]
    naming: Table,
}

fn invalid(at: impl Into<String>) -> StructureError {
    StructureError::new(ErrorCode::InvalidDocument, at)
}

fn entries<K: TryFrom<String> + Borrow<str> + Ord, T: DeserializeOwned>(
    table: Table,
    name: &'static str,
    cap: usize,
    shape: fn(&Value) -> bool,
) -> Result<BTreeMap<K, T>, StructureError> {
    if table.len() > cap {
        return Err(StructureError::limit(name));
    }
    table
        .into_iter()
        .map(|(key, value)| {
            let key =
                K::try_from(key).map_err(|_| StructureError::new(ErrorCode::InvalidKey, name))?;
            let at = || invalid(format!("{name}.{}", key.borrow()));
            if !shape(&value) {
                return Err(at());
            }
            let entry = value.try_into().map_err(|_| at())?;
            Ok((key, entry))
        })
        .collect()
}

pub(super) fn document(input: &str) -> Result<Document, StructureError> {
    let mut root = input.parse::<Table>().map_err(|e| {
        invalid(e.span().map_or_else(
            || "document".to_owned(),
            |s| format!("document@{}", s.start),
        ))
    })?;
    if root.remove("policy_version").and_then(|v| v.as_integer()) != Some(1) {
        return Err(StructureError::new(
            ErrorCode::UnsupportedVersion,
            "policy_version",
        ));
    }
    let b: Body = root.try_into().map_err(|_| invalid("document"))?;
    // Serde normally accepts positional arrays for structs, and single-entry
    // maps for unit enums. Neither is an alternative spelling in policy TOML.
    let profiles = entries(b.profiles, "profiles", 64, |v| {
        v.is_table()
            && v.get("video").is_none_or(|video| {
                video.is_table()
                    && video.get("kind").is_some_and(Value::is_str)
                    && video.get("codec").is_none_or(Value::is_str)
                    && video.get("skip_codecs").is_none_or(|xs| {
                        xs.as_array().is_some_and(|xs| xs.iter().all(Value::is_str))
                    })
            })
    })?;
    let libraries = entries(b.libraries, "libraries", 64, Value::is_str)?;
    let templates = entries(b.templates, "templates", 64, |v| {
        v.is_table() && v.get("scope").is_some_and(Value::is_str)
    })?;
    let rules = entries(b.rules, "rules", 128, |v| {
        v.is_table()
            && v.get("scope").is_some_and(Value::is_str)
            && v.get("action").and_then(Value::as_table).is_some_and(|a| {
                a.get("kind").is_some_and(Value::is_str)
                    && a.get("reason").is_none_or(Value::is_str)
            })
    })?;
    let naming = b.naming.try_into().map_err(|_| invalid("naming"))?;
    Ok(Document {
        libraries,
        profiles,
        templates,
        rules,
        naming,
    })
}
