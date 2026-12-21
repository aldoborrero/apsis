use std::mem::size_of;
use std::num::NonZeroU64;

use super::super::{AUDIO_CODECS, SUBTITLE_ROLES, Tag};
use super::{EvaluationError, Limit, MAX_FIELD_BYTES, Scope};

/// Only B3's evidence binder should construct `Known` values. It retains
/// provenance, source identity and quality details for the explanation; CEL
/// receives no source object, paths, UID, arbitrary map, metadata or callbacks.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Fact<T> {
    Known(T),
    #[default]
    Missing,
    Conflicting,
}

impl<T> Fact<T> {
    pub(crate) fn map<U>(self, f: impl FnOnce(T) -> U) -> Fact<U> {
        match self {
            Self::Known(v) => Fact::Known(f(v)),
            Self::Missing => Fact::Missing,
            Self::Conflicting => Fact::Conflicting,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Track<'a> {
    pub uid: NonZeroU64,
    pub facts: TrackFacts<'a>,
}

#[derive(Clone, Copy)]
pub enum TrackFacts<'a> {
    Video {
        dynamic_range: Fact<&'a str>,
        height: Fact<u32>,
    },
    Audio {
        language: Fact<&'a str>,
        codec: Fact<&'a str>,
        channels: Fact<u32>,
        original: Fact<bool>,
    },
    Subtitle {
        language: Fact<&'a str>,
        role: Fact<&'a str>,
    },
}

impl TrackFacts<'_> {
    #[must_use]
    pub fn scope(self) -> Scope {
        match self {
            Self::Video { .. } => Scope::Video,
            Self::Audio { .. } => Scope::Audio,
            Self::Subtitle { .. } => Scope::Subtitle,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Field {
    FileContainer,
    VideoDynamicRange,
    VideoHeight,
    AudioLanguage,
    AudioCodec,
    AudioChannels,
    AudioOriginal,
    SubtitleLanguage,
    SubtitleRole,
}

pub(super) const FIELDS: [Field; 9] = [
    Field::FileContainer,
    Field::VideoDynamicRange,
    Field::VideoHeight,
    Field::AudioLanguage,
    Field::AudioCodec,
    Field::AudioChannels,
    Field::AudioOriginal,
    Field::SubtitleLanguage,
    Field::SubtitleRole,
];

impl Field {
    /// Both map keys are engine constants, never supplied by facts or config.
    #[must_use]
    pub fn keys(self) -> (&'static str, &'static str) {
        match self {
            Self::FileContainer => ("file", "container"),
            Self::VideoDynamicRange => ("video", "dynamic_range"),
            Self::VideoHeight => ("video", "height"),
            Self::AudioLanguage => ("audio", "language"),
            Self::AudioCodec => ("audio", "codec"),
            Self::AudioChannels => ("audio", "channels"),
            Self::AudioOriginal => ("audio", "original"),
            Self::SubtitleLanguage => ("subtitle", "language"),
            Self::SubtitleRole => ("subtitle", "role"),
        }
    }
    pub(super) fn scope(self) -> Scope {
        match self {
            Self::FileContainer => Scope::File,
            Self::VideoHeight | Self::VideoDynamicRange => Scope::Video,
            Self::AudioLanguage | Self::AudioCodec | Self::AudioChannels | Self::AudioOriginal => {
                Scope::Audio
            }
            Self::SubtitleLanguage | Self::SubtitleRole => Scope::Subtitle,
        }
    }
    pub(super) fn accepts(self, value: Scalar<'_>) -> bool {
        match (self, value) {
            (Self::VideoHeight | Self::AudioChannels, Scalar::Int(n)) => {
                (1..=i64::from(u32::MAX)).contains(&n)
            }
            (Self::AudioOriginal, Scalar::Bool(_)) => true,
            (_, Scalar::Text(s)) => self.supports_text(s),
            _ => false,
        }
    }
    /// Whether a normalized text value belongs to this field's exact domain.
    /// This does not establish evidence: B3 must not use it to infer a value.
    #[must_use]
    pub fn supports_text(self, s: &str) -> bool {
        if s.len() > MAX_FIELD_BYTES {
            return false;
        }
        match self {
            Self::FileContainer => matches!(s, "matroska" | "webm" | "mp4"),
            Self::VideoDynamicRange => matches!(s, "hdr" | "sdr"),
            Self::AudioCodec => AUDIO_CODECS.contains(&s),
            Self::SubtitleRole => SUBTITLE_ROLES.contains(&s),
            Self::AudioLanguage | Self::SubtitleLanguage => {
                Tag::try_from(s.to_owned()).is_ok_and(|tag| tag.as_str() == s)
            }
            Self::VideoHeight | Self::AudioChannels | Self::AudioOriginal => false,
        }
    }
    pub(super) fn read<'a>(
        self,
        file: Fact<&'a str>,
        track: Option<TrackFacts<'a>>,
    ) -> Result<Fact<Scalar<'a>>, EvaluationError> {
        Ok(match (self, track) {
            (Self::FileContainer, _) => file.map(Scalar::Text),
            (Self::VideoDynamicRange, Some(TrackFacts::Video { dynamic_range, .. })) => {
                dynamic_range.map(Scalar::Text)
            }
            (Self::VideoHeight, Some(TrackFacts::Video { height, .. })) => {
                height.map(|n| Scalar::Int(i64::from(n)))
            }
            (Self::AudioLanguage, Some(TrackFacts::Audio { language, .. }))
            | (Self::SubtitleLanguage, Some(TrackFacts::Subtitle { language, .. })) => {
                language.map(Scalar::Text)
            }
            (Self::AudioCodec, Some(TrackFacts::Audio { codec, .. })) => codec.map(Scalar::Text),
            (Self::AudioChannels, Some(TrackFacts::Audio { channels, .. })) => {
                channels.map(|n| Scalar::Int(i64::from(n)))
            }
            (Self::AudioOriginal, Some(TrackFacts::Audio { original, .. })) => {
                original.map(Scalar::Bool)
            }
            (Self::SubtitleRole, Some(TrackFacts::Subtitle { role, .. })) => role.map(Scalar::Text),
            _ => return Err(EvaluationError::InvalidFact(self)),
        })
    }
    pub(super) fn checked_bytes(self, fact: Fact<Scalar<'_>>) -> Result<usize, EvaluationError> {
        let Fact::Known(v) = fact else { return Ok(0) };
        let bytes = match v {
            Scalar::Text(s) => s.len(),
            Scalar::Int(_) => size_of::<i64>(),
            Scalar::Bool(_) => 1,
        };
        if bytes > MAX_FIELD_BYTES {
            return Err(EvaluationError::LimitExceeded(Limit::FieldBytes));
        }
        if !self.accepts(v) {
            return Err(EvaluationError::InvalidFact(self));
        }
        Ok(bytes)
    }
}

#[derive(Clone, Copy)]
pub(super) enum Scalar<'a> {
    Bool(bool),
    Int(i64),
    Text(&'a str),
}

impl Scalar<'_> {
    pub(super) fn to_cel(self) -> cel::Value {
        match self {
            Self::Bool(b) => cel::Value::Bool(b),
            Self::Int(n) => cel::Value::Int(n),
            Self::Text(s) => cel::Value::String(s.to_owned().into()),
        }
    }
}
