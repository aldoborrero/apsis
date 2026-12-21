//! Opt-in synthetic trial. No editor, serialized plan, path, output or installation API.
use std::{
    fs::File,
    os::unix::fs::{FileExt, MetadataExt},
};

use nix::fcntl::{FcntlArg, OFlag, fcntl};
use sha2::{Digest, Sha256};

use super::{AudioMetadataTarget, MetadataEdit};
use crate::{
    media::{
        inventory,
        model::{Capture, Inventory, Manifest, Mapping, SourceIdentity, TrackUid},
        policy::observed_audio,
        preservation,
        validation::{self, NotProven, Side, physical::read_for_role, stable},
    },
    plan::policy::{Operation, Status},
    policy::{CompiledPolicy, LibraryId},
};

/// Domain-separated revision of the independently reviewed synthetic CONFIG, fixed
/// before observation. Do not derive this allowlist from the policy being checked.
pub const LAB_REVISION: &str = "f84ede12bd695356449ab4067b4bad24893f8603e860fbb91262ea418922739d";

/// The caller confirms the complete target (not a sparse edit or tool arguments).
#[derive(Clone, Copy)]
pub struct Confirmation<'a> {
    pub source: &'a SourceIdentity,
    pub revision: &'a str,
    pub library: &'a LibraryId,
    pub retained_in_order: &'a [TrackUid],
    pub target: &'a AudioMetadataTarget,
}

/// Borrows the very descriptor and policy used for admission. Not interchangeable
/// with the historical names-only trial. Does not expose a writable descriptor.
pub struct JointTrial<'a> {
    file: &'a File,
    policy: &'a CompiledPolicy,
    confirmation: Confirmation<'a>,
    edit: MetadataEdit,
    before: Manifest,
    digest: [u8; 32],
}

type Result<T> = std::result::Result<T, NotProven>;

/// Lower, lab-only bound for the 100 ms silent mono FLAC fixture and candidate.
pub const MAX_LAB_BYTES: u64 = 64 << 10;

fn check_size(size: u64) -> Result<()> {
    (1..=MAX_LAB_BYTES)
        .contains(&size)
        .then_some(())
        .ok_or(NotProven::Limit)
}

#[test]
fn lab_size_boundaries_without_allocating_media() {
    for size in [0, MAX_LAB_BYTES + 1, u64::MAX] {
        assert_eq!(check_size(size), Err(NotProven::Limit));
    }
    for size in [1, MAX_LAB_BYTES - 1, MAX_LAB_BYTES] {
        assert_eq!(check_size(size), Ok(()));
    }
}

fn bounded_ro(file: &File, id: &SourceIdentity, side: Side) -> Result<()> {
    let flags = fcntl(file, FcntlArg::F_GETFL).map_err(|_| NotProven::SourceMismatch)?;
    if flags & (OFlag::O_ACCMODE | OFlag::O_PATH).bits() != OFlag::O_RDONLY.bits() {
        return Err(NotProven::SourceMismatch);
    }
    let stat = file.metadata().map_err(|_| NotProven::SourceMismatch)?;
    if matches!(side, Side::Anonymous) && stat.mode() & 0o7777 != 0o600 {
        return Err(NotProven::SourceMismatch);
    }
    check_size(stat.len())?;
    check_size(id.size)?;
    stable(file, id, side)
}

fn source_hash(file: &File, id: &SourceIdentity) -> Result<[u8; 32]> {
    bounded_ro(file, id, Side::Source)?;
    let mut sha = Sha256::new();
    let mut buf = [0; 8192];
    let mut pos = 0;
    while pos < id.size {
        let n =
            usize::try_from((id.size - pos).min(buf.len() as u64)).map_err(|_| NotProven::Limit)?;
        file.read_exact_at(&mut buf[..n], pos)
            .map_err(|_| NotProven::SourceMismatch)?;
        sha.update(&buf[..n]);
        pos += n as u64;
    }
    stable(file, id, Side::Source)?;
    Ok(sha.finalize().into())
}

impl Confirmation<'_> {
    fn check_target(&self, policy: &CompiledPolicy) -> Result<()> {
        if self.revision != LAB_REVISION
            || policy.revision() != LAB_REVISION
            || self.library.as_str() != "movies"
            || self.target.name != "Japanese"
            || self.target.language.bibliographic != "jpn"
            || self.target.language.bcp47 != "ja"
            || self.retained_in_order != [self.target.uid]
        {
            return Err(NotProven::InvalidEdits);
        }
        Ok(())
    }

    /// Check the full confirmation against the bounded source without starting a tool.
    pub fn preflight(&self, file: &File, policy: &CompiledPolicy) -> Result<()> {
        bounded_ro(file, self.source, Side::Source)?;
        self.check_target(policy)?;
        let obs = read_for_role(file, self.source, Side::Source)?;
        let entry = obs
            .entries
            .get(&self.target.uid)
            .ok_or(NotProven::InvalidEdits)?;
        if obs.entries.len() != 1
            || entry.fields.text_padded
            || entry.fields.name.is_some()
            || entry.fields.language_bcp47.is_some()
            || entry.fields.language.as_ref() != Some(&self.target.language.bibliographic)
        {
            return Err(NotProven::InvalidEdits);
        }
        Ok(())
    }

    fn project(
        &self,
        file: &File,
        side: Side,
        inv: &Inventory,
        policy: &CompiledPolicy,
        mk: Capture<'_>,
        ff: Capture<'_>,
    ) -> Result<Option<MetadataEdit>> {
        let id = &inv.source;
        let target = self.target;
        bounded_ro(file, id, side)?;
        self.check_target(policy)?;
        if mk.source != id
            || ff.source != id
            || inv.tracks.len() != 1
            || inv.streams.len() != 1
            || inv.streams[0].ffprobe.0["codec_name"] != "flac"
            || inv.streams[0].ffprobe.0["channels"] != 1
            || inv.streams[0].ffprobe.0["sample_rate"] != "48000"
            || inv.tracks[0].mkvmerge.0["properties"]["codec_id"] != "A_FLAC"
            || !self
                .retained_in_order
                .iter()
                .copied()
                .map(Some)
                .eq(inv.tracks.iter().map(|t| t.uid))
        {
            return Err(NotProven::InvalidEdits);
        }
        let track = inv
            .tracks
            .iter()
            .find(|t| t.uid == Some(target.uid))
            .ok_or(NotProven::InvalidEdits)?;
        let Mapping::Unique { global_index, .. } = track.mapping else {
            return Err(NotProven::InventoryBlocked);
        };
        if !inv
            .streams
            .iter()
            .any(|s| s.global_index == Some(global_index) && observed_audio(track, s))
        {
            return Err(NotProven::InvalidEdits);
        }
        let obs = read_for_role(file, id, side)?;
        let fields = &obs
            .entries
            .get(&target.uid)
            .ok_or(NotProven::InvalidEdits)?
            .fields;
        if fields.text_padded || fields.language.as_ref() != Some(&target.language.bibliographic) {
            return Err(NotProven::InvalidEdits);
        }
        let plan = policy
            .plan_observation(self.library, mk, ff, &obs)
            .map_err(|_| NotProven::ProjectionUnavailable)?;
        match side {
            Side::Source if id == self.source => {
                if fields.name.is_some() || fields.language_bcp47.is_some() {
                    return Err(NotProven::InvalidEdits);
                }
                let delta = plan
                    .compare_audio_metadata(
                        id,
                        self.revision,
                        self.library,
                        self.retained_in_order,
                        target,
                    )
                    .ok_or(NotProven::InvalidEdits)?;
                Ok(Some(MetadataEdit {
                    uid: delta.uid,
                    name: Some(delta.set_name.into()),
                    language: None,
                    language_ietf: Some(delta.insert_bcp47.into()),
                }))
            }
            Side::Anonymous => {
                let r = plan.report();
                let d = plan.desired().ok_or(NotProven::ProjectionUnavailable)?;
                if r.status != Status::Assessed
                    || r.operation != Some(Operation::Noop)
                    || r.blocker.is_some()
                    || !r.reviews.is_empty()
                    || r.revision != self.revision
                    || r.library != self.library.as_str()
                    || d.source != *id
                    || d.retain_tracks != self.retained_in_order
                    || !d.titles.is_empty()
                    || d.audio_order.is_some()
                    || d.video.is_some()
                    || d.joint_audio.is_some()
                    || fields.name.as_ref() != Some(&target.name)
                    || fields.language_bcp47.as_ref() != Some(&target.language.bcp47)
                {
                    return Err(NotProven::NotIdempotent);
                }
                Ok(None)
            }
            _ => Err(NotProven::SourceMismatch),
        }
    }
}

impl<'a> JointTrial<'a> {
    /// Both captures must come from the trusted probe runner on this pinned FD.
    /// The caller checks its anchored source name around every probe and edit.
    pub fn authorize(
        file: &'a File,
        mk: Capture<'_>,
        ff: Capture<'_>,
        policy: &'a CompiledPolicy,
        confirmation: Confirmation<'a>,
    ) -> Result<Self> {
        confirmation.preflight(file, policy)?;
        if mk.source != confirmation.source || ff.source != confirmation.source {
            return Err(NotProven::SourceMismatch);
        }
        let inv = inventory::build_inventory(mk, ff).map_err(|_| NotProven::InventoryBlocked)?;
        let edit = confirmation
            .project(file, Side::Source, &inv, policy, mk, ff)?
            .ok_or(NotProven::InvalidEdits)?;
        let digest = source_hash(file, confirmation.source)?;
        Ok(Self {
            file,
            policy,
            confirmation,
            edit,
            before: preservation::manifest(inv),
            digest,
        })
    }
    #[must_use]
    pub fn edit(&self) -> &MetadataEdit {
        &self.edit
    }
    #[must_use]
    pub fn source(&self) -> &SourceIdentity {
        self.confirmation.source
    }
    pub fn check_source(&self) -> Result<()> {
        bounded_ro(self.file, self.source(), Side::Source)
    }

    /// Require the very RO source descriptor borrowed at admission.
    pub fn check_source_witness(&self, file: &File, id: &SourceIdentity) -> Result<()> {
        if !std::ptr::eq(file, self.file) || self.source() != id {
            return Err(NotProven::SourceMismatch);
        }
        self.check_source()
    }

    /// Match the proposed anonymous witness to its current stat and to this trial.
    pub fn check_candidate(&self, copy: &File, id: &SourceIdentity) -> Result<()> {
        self.check_source()?;
        bounded_ro(copy, id, Side::Anonymous)?;
        if (id.device, id.inode) == (self.source().device, self.source().inode) {
            return Err(NotProven::SourceMismatch);
        }
        Ok(())
    }

    /// Check a fresh RO capture of the independent, anonymous candidate. Neither a
    /// successful editor exit nor a satisfied plan substitutes for the byte proof.
    pub fn verify(&self, copy: &File, mk: Capture<'_>, ff: Capture<'_>) -> Result<()> {
        let id = mk.source;
        self.check_candidate(copy, id)?;
        let source = self.source();
        if id != ff.source {
            return Err(NotProven::SourceMismatch);
        }
        let after = preservation::manifest(
            inventory::build_inventory(mk, ff).map_err(|_| NotProven::InventoryBlocked)?,
        );
        validation::validate_copy(
            &self.before,
            &after,
            std::slice::from_ref(&self.edit),
            Some((self.file, copy)),
            |m| {
                let inv = &m.inventory;
                let (mk, ff) = validation::documents(inv).ok()?;
                let (file, side) = if inv.source == *source {
                    (self.file, Side::Source)
                } else if inv.source == *id {
                    (copy, Side::Anonymous)
                } else {
                    return None;
                };
                let projected = self
                    .confirmation
                    .project(
                        file,
                        side,
                        inv,
                        self.policy,
                        Capture {
                            source: &inv.source,
                            json: &mk,
                        },
                        Capture {
                            source: &inv.source,
                            json: &ff,
                        },
                    )
                    .ok()?;
                Some(projected.into_iter().collect())
            },
        )?;
        if source_hash(self.file, source)? != self.digest {
            return Err(NotProven::SourceMismatch);
        }
        bounded_ro(copy, id, Side::Anonymous)
    }
}
