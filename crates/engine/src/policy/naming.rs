//! Restricted presentation of already-bound facts; no probe interpretation or I/O.

use std::collections::BTreeMap;

mod batch;
mod template;
#[cfg(test)]
mod tests;

pub use batch::{BatchError, Incumbent, TitleDecision, TitleGate, TitleRequest};
pub use template::{
    AudioLayout, CodecKey, CompiledTemplates, Fact, ReviewReason, RoleKey, Slot, TitleFacts,
    compile_templates,
};

use serde::Deserialize;

use super::{ErrorCode, StructureError, Tag};

/// Canonical keys shared with predicate/formatting code, not display defaults.
pub const SUBTITLE_ROLES: &[&str] = &[
    "full",
    "forced",
    "sdh",
    "closed_captions",
    "commentary",
    "signs_songs",
    "descriptive",
];
pub const AUDIO_CODECS: &[&str] = &[
    "aac", "ac3", "eac3", "truehd", "flac", "dts", "opus", "vorbis", "mp3",
];

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct RawNaming {
    languages: BTreeMap<String, String>,
    roles: BTreeMap<String, String>,
    codecs: BTreeMap<String, String>,
}

/// Explicit display labels only. Missing keys have no fallback.
#[derive(Clone, Debug, Default)]
pub struct Naming {
    pub languages: BTreeMap<Tag, String>,
    pub roles: BTreeMap<String, String>,
    pub codecs: BTreeMap<String, String>,
}

impl RawNaming {
    pub(super) fn resolve(self) -> Result<Naming, StructureError> {
        let mut naming = Naming::default();
        for (table, name) in [
            (&self.languages, "naming.languages"),
            (&self.roles, "naming.roles"),
            (&self.codecs, "naming.codecs"),
        ] {
            if table.len() > 64 {
                return Err(StructureError::limit(name));
            }
            for label in table.values() {
                if label.len() > 48 {
                    return Err(StructureError::limit(name));
                }
                // A positive character list excludes controls, bidi formatting,
                // backslashes, braces, terminal escapes and invisible separators.
                if label.trim() != label
                    || !label.chars().any(char::is_alphanumeric)
                    || !label.chars().all(|c| {
                        c.is_alphanumeric()
                            || matches!(c, ' ' | '-' | '.' | '·' | '\'' | '’' | '(' | ')' | '/')
                    })
                {
                    return Err(StructureError::new(ErrorCode::InvalidLabel, name));
                }
            }
        }
        for (key, value) in self.languages {
            let tag = Tag::try_from(key)
                .map_err(|_| StructureError::new(ErrorCode::InvalidKey, "naming.languages"))?;
            if naming.languages.insert(tag, value).is_some() {
                return Err(StructureError::new(
                    ErrorCode::Duplicate,
                    "naming.languages",
                ));
            }
        }
        if !self
            .roles
            .keys()
            .all(|k| SUBTITLE_ROLES.contains(&k.as_str()))
        {
            return Err(StructureError::new(ErrorCode::InvalidKey, "naming.roles"));
        }
        if !self
            .codecs
            .keys()
            .all(|k| AUDIO_CODECS.contains(&k.as_str()))
        {
            return Err(StructureError::new(ErrorCode::InvalidKey, "naming.codecs"));
        }
        naming.roles = self.roles;
        naming.codecs = self.codecs;
        Ok(naming)
    }
}
