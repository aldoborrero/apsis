//! Read-only policy projection. No `FilePlan`, backend, path access or edit permission.
mod decision;
use super::iso;
use crate::{
    FileFacts, Probe, Profile, ProfileRule, SetValue, build_context, overrides::resolve_with_trace,
    validate_rules,
};
pub use decision::Report;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub const MAX_BYTES: usize = 65536;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u8,
    libraries: BTreeMap<String, String>,
    profiles: BTreeMap<String, Definition>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Definition {
    extends: Option<String>,
    priority: Option<Vec<String>>,
    prefer_original: Option<bool>,
    joint: Option<bool>,
    rules: Option<Vec<Rule>>,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    above_bytes: i64,
    priority: Vec<String>,
}
impl Rule {
    fn compile(&self) -> ProfileRule {
        ProfileRule {
            when: format!("size > {}", self.above_bytes),
            set: BTreeMap::from([("audio.priority".into(), SetValue(json!(self.priority)))]),
        }
    }
}
#[derive(Default, Serialize)]
struct Setting<T> {
    value: T,
    origin: Option<String>,
}
impl<T: Clone> Setting<T> {
    fn overlay(&mut self, profile: &str, value: Option<&T>) {
        if let Some(v) = value {
            self.value = v.clone();
            self.origin = Some(profile.to_owned());
        }
    }
}
#[derive(Serialize)]
pub struct Policy {
    library: String,
    profile: String,
    revision: String,
    priority: Setting<Vec<String>>,
    prefer_original: Setting<bool>,
    joint: Setting<bool>,
    rules: Setting<Vec<Rule>>,
    #[serde(skip)]
    base: Profile,
}
fn identifier(id: &str) -> bool {
    (1..=32).contains(&id.len())
        && id
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'_'))
}
fn valid(list: &[String]) -> bool {
    list.len() <= 16
        && list
            .iter()
            .enumerate()
            .all(|(i, s)| iso::canonical_base(s) == Some(s.as_str()) && !list[..i].contains(s))
}
impl Document {
    fn chain(&self, start: &str) -> Result<Vec<(&str, &Definition)>, &'static str> {
        let mut path = vec![];
        let mut next = Some(start);
        while let Some(id) = next {
            let (name, p) = self.profiles.get_key_value(id).ok_or("unknown_profile")?;
            if path.iter().any(|&(n, _)| n == id) {
                return Err("cycle");
            }
            if path.len() == 8 {
                return Err("policy_depth");
            }
            path.push((name.as_str(), p));
            next = p.extends.as_deref();
        }
        Ok(path)
    }
}

/// Resolve all references and validate even rules outside the selected path.
/// # Errors
/// Returns a stable diagnostic code for invalid configuration or selection.
pub fn select(text: &str, library: &str) -> Result<Policy, &'static str> {
    if text.len() > MAX_BYTES {
        return Err("policy_limit");
    }
    let doc: Document = toml::from_str(text).map_err(|_| "invalid_policy")?;
    if doc.version != 1
        || !(1..=64).contains(&doc.profiles.len())
        || !(1..=64).contains(&doc.libraries.len())
        || !doc
            .libraries
            .keys()
            .chain(doc.profiles.keys())
            .all(|id| identifier(id))
    {
        return Err("invalid_policy");
    }
    if doc
        .libraries
        .values()
        .any(|id| !doc.profiles.contains_key(id))
    {
        return Err("unknown_profile");
    }
    let base: Profile = serde_json::from_value(json!({
        "video": {"codec":"hevc", "skip_codecs":["hevc"]},
        "audio": {}, "subtitles": {},
        "output": {"container":"mkv", "replace_original":false}
    }))
    .map_err(|_| "invalid_profile")?;
    for (name, p) in &doc.profiles {
        doc.chain(name)?;
        if p.priority.as_ref().is_some_and(|v| !valid(v)) {
            return Err("invalid_priority");
        }
        if let Some(rules) = &p.rules {
            if rules.len() > 8
                || rules
                    .iter()
                    .any(|r| r.above_bytes < 0 || !valid(&r.priority))
            {
                return Err("invalid_rule");
            }
            validate_rules(&base, &rules.iter().map(Rule::compile).collect::<Vec<_>>())
                .map_err(|_| "invalid_rule")?;
        }
    }
    let id = doc.libraries.get(library).ok_or("unknown_library")?;
    let mut policy = Policy {
        library: library.into(),
        profile: id.clone(),
        revision: format!("{:x}", Sha256::digest(text.as_bytes())),
        priority: Setting::default(),
        prefer_original: Setting::default(),
        joint: Setting::default(),
        rules: Setting::default(),
        base,
    };
    for (name, p) in doc.chain(id)?.into_iter().rev() {
        policy.priority.overlay(name, p.priority.as_ref());
        policy
            .prefer_original
            .overlay(name, p.prefer_original.as_ref());
        policy.rules.overlay(name, p.rules.as_ref());
        if name == id {
            policy.joint.overlay(name, p.joint.as_ref());
        }
    }
    policy
        .base
        .audio
        .priority
        .clone_from(&policy.priority.value);
    Ok(policy)
}

impl Policy {
    fn effective(&self, size: u64) -> Result<(Profile, Option<usize>), &'static str> {
        let size = i64::try_from(size).map_err(|_| "policy_size")?;
        let facts = FileFacts {
            path: "",
            container: "mkv",
            duration: 0.,
            size,
        };
        let ctx = build_context(&Probe::default(), &facts).map_err(|_| "policy_context")?;
        let rules: Vec<_> = self.rules.value.iter().map(Rule::compile).collect();
        let mut winner = None;
        let profile = resolve_with_trace(&self.base, &rules, &ctx, |index| winner = Some(index))
            .map_err(|_| "policy_evaluation")?;
        Ok((profile, winner))
    }
}
