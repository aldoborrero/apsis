use std::{borrow::Borrow, collections::BTreeMap};

use serde::Deserialize;

use crate::media::canonical_base;

macro_rules! id {
    ($name:ident) => {
        #[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd)]
        #[serde(try_from = "String")]
        pub struct $name(String);

        impl TryFrom<String> for $name {
            type Error = &'static str;
            fn try_from(s: String) -> Result<Self, Self::Error> {
                if (1..=48).contains(&s.len())
                    && s.as_bytes()[0].is_ascii_lowercase()
                    && s.bytes().all(|c| {
                        c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'-')
                    })
                {
                    Ok(Self(s))
                } else {
                    Err("invalid identifier")
                }
            }
        }
        impl Borrow<str> for $name {
            fn borrow(&self) -> &str {
                self.as_str()
            }
        }
        impl $name {
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }
    };
}

id!(LibraryId);
id!(ProfileId);
id!(RuleId);
id!(TemplateId);

/// Known base only, with no truncation of regional or unsupported input.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct BaseTag(&'static str);

impl<'de> Deserialize<'de> for BaseTag {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Self::try_from(String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

impl BaseTag {
    fn parse(s: &str) -> Result<Self, &'static str> {
        canonical_base(s)
            .filter(|_| s.bytes().all(|c| c.is_ascii_lowercase()))
            .map(Self)
            .ok_or("invalid base")
    }
    #[must_use]
    pub fn as_str(self) -> &'static str {
        self.0
    }
}

impl TryFrom<String> for BaseTag {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

/// Canonical ISO base (including 639-2 aliases) and optional exact region.
/// The v1 regional subset is ES, MX, 419, US, GB, CA, FR, JP, BR and PT.
/// This is a preference key, not an identifier inferred from a title.
#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd)]
#[serde(try_from = "String")]
pub struct Tag(String);

impl Tag {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
    #[must_use]
    pub fn base(&self) -> &str {
        self.0.split_once('-').map_or(&self.0, |(base, _)| base)
    }
}

impl TryFrom<String> for Tag {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        let (base, region) = value
            .split_once('-')
            .map_or((value.as_str(), None), |(b, r)| (b, Some(r)));
        let base = BaseTag::parse(base)?.as_str();
        match region {
            None => Ok(Self(base.to_owned())),
            Some(r @ ("ES" | "MX" | "419" | "US" | "GB" | "CA" | "FR" | "JP" | "BR" | "PT")) => {
                Ok(Self(format!("{base}-{r}")))
            }
            _ => Err("invalid region"),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum TitleScope {
    Audio,
    Subtitle,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TemplateDef {
    pub scope: TitleScope,
    pub text: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum FileReason {
    ContainerReview,
    ManualCheck,
}
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum AudioReason {
    ManualCheck,
}
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum SubtitleReason {
    OutsidePreference,
    ManualCheck,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum FileAction {
    RequestReview { reason: FileReason },
}
#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum VideoAction {
    PreferPreserve {},
}
#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum AudioAction {
    UseTitle { template: TemplateId },
    RequestReview { reason: AudioReason },
}
#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SubtitleAction {
    UseTitle { template: TemplateId },
    RequestReview { reason: SubtitleReason },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule<A> {
    pub priority: i16,
    pub when: String,
    pub action: A,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "scope", rename_all = "snake_case", deny_unknown_fields)]
pub enum RuleDef {
    File(Rule<FileAction>),
    Video(Rule<VideoAction>),
    Audio(Rule<AudioAction>),
    Subtitle(Rule<SubtitleAction>),
}

impl RuleDef {
    #[must_use]
    pub fn when(&self) -> &str {
        match self {
            Self::File(r) => &r.when,
            Self::Video(r) => &r.when,
            Self::Audio(r) => &r.when,
            Self::Subtitle(r) => &r.when,
        }
    }
}

/// Exact ffprobe spelling from the inventory's Matroska video codec crosswalk.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct InputVideoCodec(pub(crate) &'static str);

impl InputVideoCodec {
    pub(crate) fn observed(name: &str) -> Option<Self> {
        crate::media::inventory::VIDEO_CODEC_IDS
            .iter()
            .find(|&&(_, n)| n == name)
            .map(|&(_, n)| Self(n))
    }
}
impl<'de> Deserialize<'de> for InputVideoCodec {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Self::observed(&String::deserialize(d)?)
            .ok_or_else(|| serde::de::Error::custom("unknown video codec"))
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum VideoPreference {
    Preserve {},
    EncodeIfNeeded {
        codec: crate::config::VideoCodec,
        skip_codecs: Vec<InputVideoCodec>,
    },
}

impl Default for VideoPreference {
    fn default() -> Self {
        Self::Preserve {}
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ProfileDef {
    pub extends: Option<ProfileId>,
    #[serde(default)]
    pub normalize_audio_metadata: bool,
    pub reorder_audio: Option<bool>,
    pub video: Option<VideoPreference>,
    pub audio_order: Option<Vec<Tag>>,
    pub subtitle_order: Option<Vec<Tag>>,
    pub outside_subtitle_review: Option<Vec<BaseTag>>,
    pub coverage_variants: Option<Vec<Tag>>,
    pub prefer_original_audio: Option<bool>,
    pub audio_title: Option<TemplateId>,
    pub subtitle_title: Option<TemplateId>,
    pub rules: Option<Vec<RuleId>>,
}

/// Provenance is absent only for a built-in default (including absent title).
#[derive(Clone, Debug, Default)]
pub struct Sourced<T> {
    pub value: T,
    pub origin: Option<ProfileId>,
}

#[derive(Clone, Debug, Default)]
pub struct ResolvedProfile {
    /// Root to leaf, inclusive.
    pub lineage: Vec<ProfileId>,
    /// Unlike presentation preferences, this opt-in is local and never inherited.
    pub normalize_audio_metadata: bool,
    pub reorder_audio: Sourced<bool>,
    pub video: Sourced<VideoPreference>,
    pub audio_order: Sourced<Vec<Tag>>,
    pub subtitle_order: Sourced<Vec<Tag>>,
    pub outside_subtitle_review: Sourced<Vec<BaseTag>>,
    pub coverage_variants: Sourced<Vec<Tag>>,
    pub prefer_original_audio: Sourced<bool>,
    pub audio_title: Sourced<Option<TemplateId>>,
    pub subtitle_title: Sourced<Option<TemplateId>>,
    pub rules: Sourced<Vec<RuleId>>,
}

pub(super) struct Document {
    pub libraries: BTreeMap<LibraryId, ProfileId>,
    pub profiles: BTreeMap<ProfileId, ProfileDef>,
    pub templates: BTreeMap<TemplateId, TemplateDef>,
    pub rules: BTreeMap<RuleId, RuleDef>,
    pub naming: super::naming::RawNaming,
}
