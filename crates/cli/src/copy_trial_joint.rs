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
        Self(fabricate(FixtureShape::LegacyLanguage).await)
    }
    pub(super) fn space(&self) -> &PrivateDir {
        &self.0.0
    }
    pub(super) fn pin(&self) -> Result<Source<'_>, Error> {
        Ok(Source(PinnedFixture::open(self.space())?))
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
    observe_pinned(
        &src.file,
        &src.source,
        || src.check(),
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
    .await
    .map_err(|_| NotProven::InventoryBlocked)?
    .map(|t| Authorized(t, false))
}

pub(super) async fn verify(
    src: &Source<'_>,
    trial: &JointTrial<'_>,
    ro: &File,
    id: &SourceIdentity,
) -> Result<(), NotProven> {
    let check = || {
        src.check()?;
        let m = ro.metadata().map_err(|_| Error::SourceChanged)?;
        if m.nlink() != 0 || identity(&m) != *id {
            return Err(Error::SourceChanged);
        }
        Ok(())
    };
    check().map_err(|_| NotProven::SourceMismatch)?;
    let verified = observe_pinned(ro, id, check, |mk, ff| Ok(trial.verify(ro, mk, ff)))
        .await
        .map_err(|_| NotProven::InventoryBlocked)?;
    check().map_err(|_| NotProven::SourceMismatch)?;
    verified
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

pub(super) async fn packets(file: &File) -> Result<Vec<Packet>, NotProven> {
    #[derive(serde::Deserialize)]
    struct Report {
        packets: Vec<Packet>,
    }
    let path = Tool::PacketProbe
        .path()
        .map_err(|_| NotProven::NoContentEvidence)?;
    let (bytes, _) = crate::media::capture(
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
    .await
    .map_err(|_| NotProven::NoContentEvidence)?;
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
    let expected_packets = packets(&src.file).await?;
    let copy = IndependentCopy::from_fixture(src).map_err(|_| NotProven::NoContentEvidence)?;
    src.check().map_err(|_| NotProven::SourceMismatch)?;
    let edited = copy.apply(EditPermit::Joint(&mut trial)).await;
    src.check().map_err(|_| NotProven::SourceMismatch)?;
    let ro = edited.map_err(|_| NotProven::NoContentEvidence)?;
    let id = identity(&ro.metadata().map_err(|_| NotProven::SourceMismatch)?);
    verify(src, &trial, &ro, &id).await?;
    let actual_packets = packets(&ro).await?;
    if expected_packets != actual_packets {
        return Err(NotProven::ContentDifference);
    }
    src.check().map_err(|_| NotProven::SourceMismatch)?;
    if identity(&ro.metadata().map_err(|_| NotProven::SourceMismatch)?) != id {
        return Err(NotProven::SourceMismatch);
    }
    Ok(())
}
