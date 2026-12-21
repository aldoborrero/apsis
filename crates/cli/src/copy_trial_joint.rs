//! Synthetic test harness only; there is deliberately no command or output handle.
use super::*;
use apsis_engine::{media::execution::joint::Confirmation, policy::CompiledPolicy};

// The private entry point takes proof of provenance, not any PinnedFixture.
// Only the one in-process fabricator can produce this witness; no path/digest
// supplied by a caller can classify a pre-existing input as synthetic.
pub(super) struct OwnedFixture(Synthetic);
pub(super) struct Source<'a>(PinnedFixture<'a>);
impl OwnedFixture {
    pub(super) async fn new() -> Self {
        Self(
            fabricate_with_cap(
                FixtureShape::LegacyLanguage,
                apsis_engine::media::execution::joint::MAX_LAB_BYTES,
            )
            .await,
        )
    }
    pub(super) fn space(&self) -> &PrivateDir {
        &self.0.0
    }
    pub(super) fn pin(&self) -> Result<Source<'_>, Error> {
        let pin = PinnedFixture::open(self.space())?;
        if !(1..=apsis_engine::media::execution::joint::MAX_LAB_BYTES).contains(&pin.source.size) {
            return Err(Error::Input);
        }
        Ok(Source(pin))
    }
}
impl<'a> std::ops::Deref for Source<'a> {
    type Target = PinnedFixture<'a>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

// The common writer cannot take a JointTrial assembled by a different caller.
pub(in super::super) struct Authorized<'a>(JointTrial<'a>, bool);
impl<'a> Authorized<'a> {
    pub(in super::super) fn take_for_editor(&mut self) -> Result<&JointTrial<'a>, Error> {
        if std::mem::replace(&mut self.1, true) {
            return Err(Error::Input);
        }
        Ok(&self.0)
    }
}
impl<'a> std::ops::Deref for Authorized<'a> {
    type Target = JointTrial<'a>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

pub(super) async fn admit<'a>(
    src: &'a Source<'_>,
    policy: &'a CompiledPolicy,
    confirmation: Confirmation<'a>,
) -> Result<Authorized<'a>, NotProven> {
    let check = || {
        src.check().map_err(|_| NotProven::SourceMismatch)?;
        confirmation.preflight(&src.file, policy)
    };
    check()?;
    let admitted = observe_pinned(
        &src.file,
        &src.source,
        || check().map_err(|_| Error::SourceChanged),
        |mk, ff| {
            Ok(JointTrial::authorize(
                &src.file,
                mk,
                ff,
                policy,
                confirmation,
            ))
        },
    )
    .await;
    check()?;
    admitted
        .map_err(|_| NotProven::InventoryBlocked)?
        .map(|t| Authorized(t, false))
}

pub(super) async fn verify(
    src: &Source<'_>,
    trial: &JointTrial<'_>,
    ro: &File,
    id: &SourceIdentity,
) -> Result<(), NotProven> {
    let witness = Witness::Candidate(ro, id);
    let check = || witness.check(src, trial);
    check()?;
    let verified = observe_pinned(
        ro,
        id,
        || check().map_err(|_| Error::SourceChanged),
        |mk, ff| Ok(trial.verify(ro, mk, ff)),
    )
    .await;
    check()?;
    verified.map_err(|_| NotProven::InventoryBlocked)?
}

pub(super) enum Witness<'a> {
    Source,
    Candidate(&'a File, &'a SourceIdentity),
}

impl Witness<'_> {
    pub(super) fn check(&self, src: &Source<'_>, trial: &JointTrial<'_>) -> Result<(), NotProven> {
        src.check().map_err(|_| NotProven::SourceMismatch)?;
        trial.check_source_witness(&src.file, &src.source)?;
        match self {
            Self::Source => Ok(()),
            Self::Candidate(ro, id) => trial.check_candidate(ro, id),
        }
    }
}

/// Independent observation for this 100 ms fixture: every demuxed packet,
/// not a sample. Missing fields are not evidence of equality.
#[derive(serde::Deserialize, PartialEq, Eq)]
pub(super) struct Packet {
    stream_index: u32,
    pts: i64,
    dts: i64,
    duration: u64,
    pos: String,
    pub(super) size: String,
    flags: String,
    data_hash: String,
}

pub(super) async fn packets(
    src: &Source<'_>,
    trial: &JointTrial<'_>,
    witness: Witness<'_>,
) -> Result<Vec<Packet>, NotProven> {
    #[derive(serde::Deserialize)]
    struct Report {
        packets: Vec<Packet>,
    }
    witness.check(src, trial)?;
    let file = match witness {
        Witness::Source => &src.file,
        Witness::Candidate(ro, _) => ro,
    };
    let path = Tool::PacketProbe
        .path()
        .map_err(|_| NotProven::NoContentEvidence)?;
    let captured = crate::media::capture(
        path.to_str().ok_or(NotProven::NoContentEvidence)?,
        &[
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-format_whitelist",
            "matroska,webm",
            "-show_packets",
            "-show_data_hash",
            "sha256",
            "-show_entries",
            "packet=stream_index,pts,dts,duration,pos,size,flags,data_hash",
            "-of",
            "json",
            "-i",
        ],
        file,
        0,
    )
    .await;
    witness.check(src, trial)?;
    let (bytes, _) = captured.map_err(|_| NotProven::NoContentEvidence)?;
    if bytes.len() > 16384 {
        return Err(NotProven::Limit);
    }
    let r: Report = serde_json::from_slice(&bytes).map_err(|_| NotProven::NoContentEvidence)?;
    if !(1..=16).contains(&r.packets.len())
        || r.packets.iter().any(|p| {
            p.duration == 0
                || p.size.parse::<u64>().map_or(true, |s| s == 0 || s > 65536)
                || p.pos.parse::<u64>().is_err()
                || !p
                    .data_hash
                    .strip_prefix("SHA256:")
                    .is_some_and(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
        })
    {
        return Err(NotProven::NoContentEvidence);
    }
    Ok(r.packets)
}

pub(super) async fn exercise(
    src: &Source<'_>,
    policy: &CompiledPolicy,
    confirmation: Confirmation<'_>,
) -> Result<(), NotProven> {
    let mut trial = admit(src, policy, confirmation).await?;
    let expected_packets = packets(src, &trial, Witness::Source).await?;
    let copy = IndependentCopy::from_fixture(src).map_err(|_| NotProven::NoContentEvidence)?;
    src.check().map_err(|_| NotProven::SourceMismatch)?;
    let edited = copy.apply(EditPermit::Joint(&mut trial)).await;
    src.check().map_err(|_| NotProven::SourceMismatch)?;
    let ro = edited.map_err(|_| NotProven::NoContentEvidence)?;
    let id = identity(&ro.metadata().map_err(|_| NotProven::SourceMismatch)?);
    verify(src, &trial, &ro, &id).await?;
    let actual_packets = packets(src, &trial, Witness::Candidate(&ro, &id)).await?;
    if expected_packets != actual_packets {
        return Err(NotProven::ContentDifference);
    }
    src.check().map_err(|_| NotProven::SourceMismatch)?;
    if identity(&ro.metadata().map_err(|_| NotProven::SourceMismatch)?) != id {
        return Err(NotProven::SourceMismatch);
    }
    Ok(())
}
