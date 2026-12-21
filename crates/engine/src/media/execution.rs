//! Authorization for a disposable metadata-edit trial, never for a library file.
//! No command strings, deserialization, remediation, or default selection of edits.

#[cfg(all(target_os = "linux", feature = "disposable-joint-lab"))]
pub mod joint;
mod metadata;
pub(crate) use metadata::{AudioDeclarations, AudioSlice, JointIntent};
pub use metadata::{AudioMetadataDelta, AudioMetadataTarget, LanguagePair};

use std::collections::BTreeSet;

use super::{
    bindings::Bindings,
    coverage::{CoverageResult, analyze_coverage},
    languages::analyze_languages,
    model::{Advice, Inventory, LibraryKind, PolicyResult, SourceIdentity, TrackUid},
    policy::{advise, observed_audio},
};

/// Per-descriptor ceiling for this in-memory, synthetic trial only.
pub const MAX_TRIAL_BYTES: u64 = 16 << 20;

/// The exact expected changes on one UID; `None` means leave the field alone.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MetadataEdit {
    pub uid: TrackUid,
    pub name: Option<String>,
    pub language: Option<String>,
    pub language_ietf: Option<String>,
}

/// Cannot be constructed from a serialized plan. Only usable on an independent trial copy.
#[derive(Debug)]
pub struct DisposableCopyTrial {
    source: SourceIdentity,
    library: LibraryKind,
    edits: Vec<MetadataEdit>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TrialVeto {
    SourceChanged,
    Blocked,
    NotAuthorized,
}

fn valid_trial_name(target: &str) -> bool {
    !target.is_empty() && target.len() <= 128 && !target.chars().any(char::is_control)
}

impl DisposableCopyTrial {
    /// `inventory` must be the trusted reader's live capture, not imported JSON.
    /// The caller must independently opt in to each UID, field, and target value.
    /// Even a safe suggestion is not permission. A mixed request fails as a unit.
    pub fn authorize(
        inventory: &Inventory,
        library: LibraryKind,
        confirmed_source: &SourceIdentity,
        requested: &[MetadataEdit],
    ) -> Result<Self, TrialVeto> {
        let edits = Self::project(inventory, library, confirmed_source, requested)?;
        if edits != requested {
            // A stale request is not fresh permission, even if already satisfied.
            return Err(TrialVeto::NotAuthorized);
        }
        Ok(Self {
            source: confirmed_source.clone(),
            library,
            edits,
        })
    }

    /// Re-evaluate only the explicitly requested UIDs/fields on a fresh pinned
    /// capture. A satisfied request is empty only for a neutral, still-eligible
    /// Keep with no pending advice and matching names in both observations.
    pub fn reproject(
        &self,
        inventory: &Inventory,
        confirmed_source: &SourceIdentity,
    ) -> Result<Vec<MetadataEdit>, TrialVeto> {
        Self::project(inventory, self.library, confirmed_source, &self.edits)
    }

    fn project(
        inventory: &Inventory,
        library: LibraryKind,
        confirmed_source: &SourceIdentity,
        requested: &[MetadataEdit],
    ) -> Result<Vec<MetadataEdit>, TrialVeto> {
        if inventory.source != *confirmed_source {
            return Err(TrialVeto::SourceChanged);
        }
        if !(1..=MAX_TRIAL_BYTES).contains(&inventory.source.size) || !inventory.blockers.is_empty()
        {
            return Err(TrialVeto::Blocked);
        }
        let labels = analyze_languages(inventory);
        let advice = advise(inventory, &labels, library);
        let coverage = analyze_coverage(inventory, &labels, &advice);
        let (
            PolicyResult::Advisory { by_uid },
            CoverageResult::Advisory {
                review_groups,
                unresolved_audio,
                unresolved_subtitles,
                by_declared_variant,
                ..
            },
        ) = (advice.result, coverage.result)
        else {
            return Err(TrialVeto::Blocked);
        };
        let mut veto: BTreeSet<_> = unresolved_audio
            .into_iter()
            .chain(unresolved_subtitles)
            .collect();
        for group in review_groups {
            veto.extend(group.by_variant.into_values().flatten());
        }
        for variant in by_declared_variant.into_values() {
            veto.extend(variant.special_subtitles);
            veto.extend(variant.unknown_role_subtitles);
        }
        // Strict first slice: names only on unreviewed audio. Do not write either
        // language field (the editor may implicitly synchronize both); do not infer
        // ordinary subtitles from missing flags/labels. Cap argv and deny repeats.
        if requested.len() > 32 {
            return Err(TrialVeto::NotAuthorized);
        }
        let mut blockers = vec![];
        let bindings = Bindings::new(inventory, &mut blockers);
        if !blockers.is_empty() {
            return Err(TrialVeto::Blocked);
        }
        let mut pending = Vec::new();
        for e in requested {
            let Some((track, stream)) = bindings
                .tracks
                .get(&e.uid)
                .copied()
                .flatten()
                .and_then(|i| inventory.tracks.get(i))
                .zip(bindings.streams.get(&e.uid))
            else {
                return Err(TrialVeto::NotAuthorized);
            };
            let Some(d) = by_uid.get(&e.uid) else {
                return Err(TrialVeto::NotAuthorized);
            };
            let (
                Some(target),
                Advice::Keep {
                    name,
                    language: None,
                    language_ietf: None,
                },
            ) = (&e.name, &d.advice)
            else {
                return Err(TrialVeto::NotAuthorized);
            };
            if !observed_audio(track, stream)
                || !veto.insert(e.uid)
                || d.reasons != ["preserve_audio"]
                || e.language.is_some()
                || e.language_ietf.is_some()
                || !valid_trial_name(target)
            {
                return Err(TrialVeto::NotAuthorized);
            }
            match name {
                Some(n) if n == target => pending.push(e.clone()),
                None if track.mkvmerge.0["properties"]["track_name"].as_str() == Some(target)
                    && stream.ffprobe.0["tags"]["title"].as_str() == Some(target) => {}
                _ => return Err(TrialVeto::NotAuthorized),
            }
        }
        Ok(pending)
    }

    #[must_use]
    pub fn source(&self) -> &SourceIdentity {
        &self.source
    }

    #[must_use]
    pub fn edits(&self) -> &[MetadataEdit] {
        &self.edits
    }
}
