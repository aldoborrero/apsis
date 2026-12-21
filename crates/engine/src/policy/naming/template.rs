use std::collections::BTreeMap;

use icu_normalizer::ComposingNormalizer;

use super::{AUDIO_CODECS, Naming, SUBTITLE_ROLES};
use crate::policy::{
    ErrorCode, ResolvedDocument, StructureError, TEMPLATE_BYTES, Tag, TemplateDef, TemplateId,
    TitleScope,
};

const MAX_SEGMENTS: usize = 16;
const TITLE_BYTES: usize = 128;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Slot {
    Language,
    Codec,
    Layout,
    Role,
}

/// The binder, not a template, establishes provenance and corroboration for a UID.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fact<T> {
    Corroborated(T),
    Missing,
    Conflicting,
}

impl<T: Copy> Fact<T> {
    fn require(self, slot: Slot) -> Result<T, ReviewReason> {
        match self {
            Self::Corroborated(value) => Ok(value),
            Self::Missing => Err(ReviewReason::MissingFact(slot)),
            Self::Conflicting => Err(ReviewReason::ConflictingFact(slot)),
        }
    }
}

/// These constructors accept canonical keys only. They do not normalize observations.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CodecKey(&'static str);
impl CodecKey {
    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        AUDIO_CODECS.iter().copied().find(|k| *k == key).map(Self)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RoleKey(&'static str);
impl RoleKey {
    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        SUBTITLE_ROLES.iter().copied().find(|k| *k == key).map(Self)
    }
}

/// Technical notation only. Construct *after* verifying layout and channel count together.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AudioLayout {
    Mono,
    Stereo,
    Surround51,
    Surround71,
}
impl AudioLayout {
    fn notation(self) -> &'static str {
        match self {
            Self::Mono => "1.0",
            Self::Stereo => "2.0",
            Self::Surround51 => "5.1",
            Self::Surround71 => "7.1",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum TitleFacts<'a> {
    Audio {
        language: Fact<&'a Tag>,
        codec: Fact<CodecKey>,
        layout: Fact<AudioLayout>,
    },
    Subtitle {
        language: Fact<&'a Tag>,
        role: Fact<RoleKey>,
    },
}
impl TitleFacts<'_> {
    pub(super) fn scope(self) -> TitleScope {
        match self {
            Self::Audio { .. } => TitleScope::Audio,
            Self::Subtitle { .. } => TitleScope::Subtitle,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReviewReason {
    MissingFact(Slot),
    ConflictingFact(Slot),
    MissingLabel(Slot),
    InvalidOutput,
    ProtectedTitle,
    UncertainTitle,
    NameCollision,
}

#[derive(Debug)]
enum Segment {
    Literal(String),
    Slot(Slot),
}

#[derive(Debug)]
pub(super) struct Template {
    pub(super) scope: TitleScope,
    segments: Vec<Segment>,
}

fn push(segments: &mut Vec<Segment>, value: Segment) -> Result<(), ErrorCode> {
    if segments.len() == MAX_SEGMENTS {
        return Err(ErrorCode::LimitExceeded);
    }
    segments.push(value);
    Ok(())
}

fn flush(segments: &mut Vec<Segment>, literal: &mut String) -> Result<(), ErrorCode> {
    if !literal.is_empty() {
        push(segments, Segment::Literal(std::mem::take(literal)))?;
    }
    Ok(())
}

impl Template {
    fn compile(def: &TemplateDef) -> Result<Self, ErrorCode> {
        if def.text.len() > TEMPLATE_BYTES {
            return Err(ErrorCode::LimitExceeded);
        }
        let mut rest = def.text.as_str();
        let mut segments = Vec::new();
        let mut literal = String::new();
        let mut seen = Vec::new();
        while let Some(c) = rest.chars().next() {
            rest = &rest[c.len_utf8()..];
            match c {
                '{' | '}' if rest.starts_with(c) => {
                    flush(&mut segments, &mut literal)?;
                    push(&mut segments, Segment::Literal(c.to_string()))?;
                    rest = &rest[1..];
                }
                '{' => {
                    flush(&mut segments, &mut literal)?;
                    let (key, tail) = rest.split_once('}').ok_or(ErrorCode::InvalidDocument)?;
                    let slot = match (key, def.scope) {
                        ("language", _) => Slot::Language,
                        ("codec", TitleScope::Audio) => Slot::Codec,
                        ("layout", TitleScope::Audio) => Slot::Layout,
                        ("role", TitleScope::Subtitle) => Slot::Role,
                        _ => return Err(ErrorCode::InvalidDocument),
                    };
                    if seen.contains(&slot) {
                        return Err(ErrorCode::InvalidDocument);
                    }
                    seen.push(slot);
                    push(&mut segments, Segment::Slot(slot))?;
                    rest = tail;
                }
                ' ' | '(' | ')' | '/' | '-' | '•' | '·' | ':' | ',' => literal.push(c),
                _ => return Err(ErrorCode::InvalidDocument),
            }
        }
        flush(&mut segments, &mut literal)?;
        if !seen.contains(&Slot::Language) {
            return Err(ErrorCode::InvalidDocument);
        }
        Ok(Self {
            scope: def.scope,
            segments,
        })
    }

    pub(super) fn render(
        &self,
        facts: TitleFacts<'_>,
        naming: &Naming,
    ) -> Result<String, ReviewReason> {
        let mut output = String::new();
        for segment in &self.segments {
            let slot = match segment {
                Segment::Literal(text) => {
                    output.push_str(text);
                    continue;
                }
                Segment::Slot(slot) => *slot,
            };
            // Compiled scope and fact scope have already been checked by the batch gate.
            let value = match (slot, facts) {
                (
                    Slot::Language,
                    TitleFacts::Audio { language, .. } | TitleFacts::Subtitle { language, .. },
                ) => naming
                    .languages
                    .get(language.require(slot)?)
                    .map(String::as_str),
                (Slot::Codec, TitleFacts::Audio { codec, .. }) => naming
                    .codecs
                    .get(codec.require(slot)?.0)
                    .map(String::as_str),
                (Slot::Role, TitleFacts::Subtitle { role, .. }) => {
                    naming.roles.get(role.require(slot)?.0).map(String::as_str)
                }
                (Slot::Layout, TitleFacts::Audio { layout, .. }) => {
                    Some(layout.require(slot)?.notation())
                }
                _ => None,
            };
            output.push_str(value.ok_or(ReviewReason::MissingLabel(slot))?);
        }
        let normalized = ComposingNormalizer::new_nfc().normalize(&output);
        if normalized.is_empty()
            || normalized.len() > TITLE_BYTES
            || normalized.chars().any(char::is_control)
        {
            return Err(ReviewReason::InvalidOutput);
        }
        Ok(normalized.into_owned())
    }
}

/// Owned snapshot; labels and compiled segments cannot be mixed across revisions.
#[derive(Debug)]
pub struct CompiledTemplates {
    pub(super) templates: BTreeMap<TemplateId, Template>,
    pub(super) naming: Naming,
}

impl CompiledTemplates {
    pub(crate) fn slots(&self, id: &TemplateId) -> impl Iterator<Item = Slot> + '_ {
        self.templates[id].segments.iter().filter_map(|s| match s {
            Segment::Slot(slot) => Some(*slot),
            Segment::Literal(_) => None,
        })
    }
}

/// Admit every template (also unused ones). This stage alone does not validate predicates.
pub fn compile_templates(doc: &ResolvedDocument) -> Result<CompiledTemplates, StructureError> {
    let mut templates = BTreeMap::new();
    for (id, def) in doc.templates() {
        let compiled = Template::compile(def)
            .map_err(|code| StructureError::new(code, format!("templates.{}.text", id.as_str())))?;
        templates.insert(id.clone(), compiled);
    }
    Ok(CompiledTemplates {
        templates,
        naming: doc.naming().clone(),
    })
}
