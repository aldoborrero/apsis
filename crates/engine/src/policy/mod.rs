//! V1 advisory policies. Only `compile_policy` admits the complete document.
//! No I/O or execution permissions. The UID-bound planning consumer is `plan::policy`.

use std::collections::BTreeMap;

mod decode;
mod evaluation;
pub use evaluation::*;
mod model;
pub mod naming;
pub mod predicates;
mod resolve;
#[cfg(test)]
mod tests;

pub use model::{
    AudioAction, AudioReason, BaseTag, FileAction, FileReason, InputVideoCodec, LibraryId,
    ProfileId, ResolvedProfile, Rule, RuleDef, RuleId, Sourced, SubtitleAction, SubtitleReason,
    Tag, TemplateDef, TemplateId, TitleScope, VideoAction, VideoPreference,
};
pub use naming::{AUDIO_CODECS, Naming, SUBTITLE_ROLES};

pub const DOCUMENT_BYTES: usize = 64 * 1024;
pub const WHEN_BYTES: usize = 192;
pub const TEMPLATE_BYTES: usize = 128;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ErrorCode {
    InvalidDocument,
    UnsupportedVersion,
    LimitExceeded,
    UnknownReference,
    ScopeMismatch,
    Cycle,
    Duplicate,
    InvalidKey,
    InvalidLabel,
    ReviewConflict,
}

/// First error only, in deterministic order. Never retain parser messages,
/// unvalidated keys, source excerpts, predicate text or operator labels.
#[derive(Debug, thiserror::Error, Eq, PartialEq)]
#[error("{code:?} at {location}")]
pub struct StructureError {
    pub code: ErrorCode,
    pub location: String,
}

impl StructureError {
    fn new(code: ErrorCode, location: impl Into<String>) -> Self {
        Self {
            code,
            location: location.into(),
        }
    }
    fn limit(location: impl Into<String>) -> Self {
        Self::new(ErrorCode::LimitExceeded, location)
    }
}

/// Structural snapshot for the next compilation stages, including unused definitions.
#[derive(Debug)]
pub struct ResolvedDocument {
    libraries: BTreeMap<LibraryId, ProfileId>,
    profiles: BTreeMap<ProfileId, ResolvedProfile>,
    templates: BTreeMap<TemplateId, TemplateDef>,
    rules: BTreeMap<RuleId, RuleDef>,
    naming: Naming,
}

impl ResolvedDocument {
    #[must_use]
    pub fn libraries(&self) -> &BTreeMap<LibraryId, ProfileId> {
        &self.libraries
    }
    #[must_use]
    pub fn profiles(&self) -> &BTreeMap<ProfileId, ResolvedProfile> {
        &self.profiles
    }
    #[must_use]
    pub fn templates(&self) -> &BTreeMap<TemplateId, TemplateDef> {
        &self.templates
    }
    #[must_use]
    pub fn rules(&self) -> &BTreeMap<RuleId, RuleDef> {
        &self.rules
    }
    #[must_use]
    pub fn naming(&self) -> &Naming {
        &self.naming
    }
    #[must_use]
    pub fn for_library(&self, id: &LibraryId) -> Option<&ResolvedProfile> {
        self.profiles.get(self.libraries.get(id)?)
    }
}

/// Parse bounded UTF-8 TOML and resolve all references and inheritance. Does
/// not certify the contents of `when` or `text` for use.
pub fn resolve_document(bytes: &[u8]) -> Result<ResolvedDocument, StructureError> {
    if bytes.len() > DOCUMENT_BYTES {
        return Err(StructureError::limit("document"));
    }
    let input = std::str::from_utf8(bytes)
        .map_err(|_| StructureError::new(ErrorCode::InvalidDocument, "document"))?;
    resolve::document(decode::document(input)?)
}
