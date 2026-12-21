//! Opt-in lab only. No path, plan, UID list or output accepted by the trial.
//! A physical reorder is NOT a metadata-only edit. Keep the candidate private
//! and disposable even when the new observation is a policy fixed point.
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU64;
use std::process::Stdio;

use apsis_engine::{
    media::model::{Mapping, TrackKind, TrackUid},
    plan::policy::{Operation, PolicyPlan, Status},
    policy::{CompiledPolicy, LibraryId, compile_policy},
};

use super::*;
use crate::media::{build_inventory, observe_pinned};

#[path = "copy_trial_remux/evidence.rs"]
mod evidence;
#[path = "copy_trial_remux/fixture.rs"]
mod fixture;
#[path = "copy_trial_remux/header.rs"]
mod header;

const EN: TrackUid = uid(9_007_199_254_741_011);
const VID: TrackUid = uid(9_007_199_254_741_013);
const ES: TrackUid = uid(9_007_199_254_741_017);
const CAP: u64 = 1 << 20; // per scratch inode, smaller than MAX_TRIAL_BYTES
const DOC: &[u8] = b"policy_version=1\n[libraries]\nx='lab'\n[profiles.lab]\naudio_order=['es-MX','en-GB']\nreorder_audio=true\n";
const fn uid(n: u64) -> TrackUid {
    TrackUid(NonZeroU64::new(n).unwrap())
}

fn anon() -> Result<File, Error> {
    anonymous_file(PrivateDir::new().map_err(|_| Error::Internal)?)
}
fn held(file: &File) -> PathBuf {
    PathBuf::from(format!(
        "/proc/{}/fd/{}",
        std::process::id(),
        file.as_raw_fd()
    ))
}
fn limited(tool: PathBuf) -> Result<Command, Error> {
    let mut command = Command::new(Tool::Limit.path()?);
    command
        .args([
            "--core=0:0",
            "--cpu=6:7",
            &format!("--fsize={CAP}:{CAP}"),
            "--",
        ])
        .arg(tool)
        .current_dir("/")
        .stdin(Stdio::null())
        .env_clear()
        .env("LC_ALL", "C.UTF-8")
        .env("HOME", "/dev/null")
        .env("TMPDIR", "/dev/null")
        .env("XDG_CONFIG_HOME", "/dev/null");
    Ok(command)
}
async fn quiet(cmd: Command) -> Result<(), Error> {
    let (out, _) = probe::capture(cmd, Some(0)).await?;
    if out.is_empty() {
        Ok(())
    } else {
        Err(Error::MediaFailed)
    }
}

/// Lower only a total permutation of the audio UID set in one verified
/// inventory. MKV input IDs are local addresses, never cross-file identities.
/// Non-audio slots are not moved; mkvmerge must receive *all* track IDs.
fn track_order(inv: &Inventory, requested: &[TrackUid]) -> Option<String> {
    if !inv.blockers.is_empty() || inv.tracks.is_empty() {
        return None;
    }
    let mut ids = BTreeMap::new();
    let mut used = BTreeSet::new();
    let mut audio = BTreeSet::new();
    for t in &inv.tracks {
        let (uid, id) = (t.uid?, t.mkvmerge_id?);
        if !matches!(t.mapping, Mapping::Unique { .. })
            || ids.insert(uid, id).is_some()
            || !used.insert(id)
        {
            return None;
        }
        if t.kind == TrackKind::Audio {
            audio.insert(uid);
        }
    }
    if requested.len() != audio.len() || requested.iter().copied().collect::<BTreeSet<_>>() != audio
    {
        return None;
    }
    let mut next = requested.iter();
    inv.tracks
        .iter()
        .map(|t| {
            let uid = if t.kind == TrackKind::Audio {
                *next.next()?
            } else {
                t.uid?
            };
            Some(format!("0:{}", ids.get(&uid)?))
        })
        .collect::<Option<Vec<_>>>()
        .map(|v| v.join(","))
}

async fn observation(
    file: &File,
    source: &SourceIdentity,
    check: impl Fn() -> Result<(), Error>,
    policy: &CompiledPolicy,
    lib: &LibraryId,
) -> Result<(Manifest, PolicyPlan), Error> {
    observe_pinned(file, source, check, |m, f| {
        Ok((
            preservation::manifest(build_inventory(m, f)?),
            policy
                .plan_captures(lib, m, f)
                .map_err(|_| Error::Internal)?,
        ))
    })
    .await
}

/// The only physical experiment: the request is a constant written by the
/// fixture author, not extracted from the planner. No filters or fallback.
async fn reorder_fixture(
    src: &PinnedFixture<'_>,
    inv: &Inventory,
    header: Option<&header::FixtureHeader>,
) -> Result<File, Error> {
    src.check()?;
    if inv.source != src.source
        || inv.tracks.iter().map(|t| (t.uid, t.kind)).ne([
            (Some(EN), TrackKind::Audio),
            (Some(VID), TrackKind::Video),
            (Some(ES), TrackKind::Audio),
        ])
    {
        return Err(Error::Input);
    }
    let order = track_order(inv, &[ES, EN]).ok_or(Error::Input)?;
    let sink = anon()?;
    let mut cmd = limited(Tool::Muxer.path()?)?;
    let opts = header.map(|h| h.options(src)).transpose()?;
    if let Some(record) = opts.as_ref() {
        cmd.arg(format!("@{}", held(record).display()));
    }
    cmd.args(["--quiet", "-o"])
        .arg(held(&sink))
        .arg("--track-order")
        .arg(order)
        .arg("/proc/self/fd/0")
        .stdin(src.file.try_clone().map_err(|_| Error::Input)?);
    let result = quiet(cmd).await;
    src.check()?;
    result?;
    let ro = File::open(fd_path(&sink)).map_err(|_| Error::Internal)?;
    let m = ro.metadata().map_err(|_| Error::Internal)?;
    if !m.is_file()
        || m.nlink() != 0
        || m.mode() & 0o7777 != 0o600
        || !(1..=CAP).contains(&m.len())
        || (m.dev(), m.ino()) == (src.source.device, src.source.inode)
        || identity(&m) != identity(&sink.metadata().map_err(|_| Error::Internal)?)
    {
        return Err(Error::SourceChanged);
    }
    Ok(ro)
}

#[track_caller]
fn ok<T>(result: Result<T, Error>) -> T {
    result.unwrap_or_else(|e| panic!("{}", e.public().1))
}

#[tokio::test]
#[ignore = "isolated synthetic reorder; requires pinned CPU tools and O_TMPFILE"]
async fn fixed_audio_permutation_is_not_preservation_proof() {
    trial(Variant::Ordinary).await;
}

#[tokio::test]
#[ignore = "isolated synthetic Segment Info trial; requires pinned CPU tools and O_TMPFILE"]
async fn preserving_two_header_leaves_is_not_preservation_proof() {
    trial(Variant::KeepFixtureHeader).await;
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Variant {
    Ordinary,
    KeepFixtureHeader,
}

async fn trial(variant: Variant) {
    let policy = compile_policy(DOC).unwrap();
    let lib = LibraryId::try_from("x".to_owned()).unwrap();
    let space = ok(fixture::make().await);
    let src = ok(PinnedFixture::open(&space.0));
    let original = fixture::bytes(&src.file).unwrap();
    let (before, p) = ok(observation(&src.file, &src.source, || src.check(), &policy, &lib).await);
    let r = p.report();
    assert_eq!(r.status, Status::Review);
    assert_eq!(
        r.operation,
        Some(Operation::Remux),
        "{:?}",
        r.reviews.iter().map(|v| v.reason).collect::<Vec<_>>()
    );
    assert_eq!(
        r.reviews.iter().map(|v| v.reason).collect::<Vec<_>>(),
        [
            "auxiliary_preservation_unproven",
            "output_preservation_unproven"
        ]
    );
    let d = p.desired().unwrap();
    assert_eq!(d.source, src.source);
    assert_eq!(d.retain_tracks, [EN, VID, ES]);
    assert!(d.titles.is_empty() && d.video.is_none());
    assert_eq!(d.audio_order.as_deref(), Some([ES, EN].as_slice()));
    let inv = &before.inventory;
    let header = match variant {
        Variant::Ordinary => None,
        Variant::KeepFixtureHeader => {
            // M3 binds the physical source descriptors and TrackNumbers to
            // the complete inventory by UID. Do not pass an anonymous output
            // off as a source to that reader: its source-only gate is intact.
            let physical =
                apsis_engine::media::validation::physical::read_observation(&src.file, &inv.source)
                    .unwrap();
            let view =
                apsis_engine::media::languages::projection::project(&physical, Some(inv)).unwrap();
            assert_eq!(view.inventory_blockers.as_deref(), Some([].as_slice()));
            assert_eq!(
                view.by_uid[&EN].physical.fields.language_bcp47.as_deref(),
                Some("en-GB")
            );
            assert_eq!(
                view.by_uid[&ES].physical.fields.language_bcp47.as_deref(),
                Some("es-MX")
            );
            Some(ok(header::FixtureHeader::inspect(&src.file, inv).await))
        }
    };
    for bad in [&[EN][..], &[ES, ES], &[VID, EN], &[ES, EN, VID]] {
        assert!(track_order(inv, bad).is_none());
    }
    let mut stale = inv.clone();
    stale.source.ctime_ns += 1;
    assert!(matches!(
        reorder_fixture(&src, &stale, header.as_ref()).await,
        Err(Error::Input)
    ));
    let mut invalid = inv.clone();
    invalid.tracks[0].mkvmerge_id = inv.tracks[2].mkvmerge_id;
    assert!(track_order(&invalid, &[ES, EN]).is_none());
    invalid.tracks[0].mkvmerge_id = inv.tracks[0].mkvmerge_id;
    invalid.tracks[0].mapping = Mapping::Missing;
    assert!(track_order(&invalid, &[ES, EN]).is_none());
    let src_packets = ok(evidence::packets(&src.file, inv).await);
    let ro = ok(reorder_fixture(&src, inv, header.as_ref()).await);
    let out_id = identity(&ro.metadata().unwrap());
    let check = || {
        src.check()?;
        let m = ro.metadata().map_err(|_| Error::SourceChanged)?;
        (m.nlink() == 0 && identity(&m) == out_id)
            .then_some(())
            .ok_or(Error::SourceChanged)
    };
    let (after, p2) = ok(observation(&ro, &out_id, check, &policy, &lib).await);
    assert_eq!(r.revision, p2.report().revision);
    assert_eq!(p2.report().status, Status::Assessed);
    assert_eq!(p2.report().operation, Some(Operation::Noop));
    let d2 = p2.desired().unwrap();
    assert_eq!(d2.source, out_id);
    assert_eq!(d2.retain_tracks, [ES, VID, EN]);
    assert!(d2.audio_order.is_none() && d2.titles.is_empty() && d2.video.is_none());
    let dst_packets = ok(evidence::packets(&ro, &after.inventory).await);
    if let Some(h) = header {
        ok(h.check_rejections(&src, inv).await);
        let output = ok(header::FixtureHeader::inspect(&ro, &after.inventory).await);
        assert!(h.same_values(&output));
        h.check_stream_copy(&output);
        // A metadata-only validator must still reject this UID permutation
        // even if its caller asks for a real, well-formed title delta.
        let title = [MetadataEdit {
            uid: EN,
            name: Some("fixture".into()),
            language: None,
            language_ietf: None,
        }];
        assert_eq!(
            validate_copy(&before, &after, &title, Some((&src.file, &ro)), |_| Some(
                title.to_vec()
            )),
            Err(NotProven::MetadataDifference)
        );
        evidence::explain(
            &before,
            &after,
            &src_packets,
            &dst_packets,
            (h.ticks, output.ticks),
        );
        assert!(matches!(output.options(&src), Err(Error::SourceChanged)));
        println!(
            "Both canonical SegmentUID and DateUTC leaves match byte-for-byte, including nanosecond precision; anonymous unpublished fixture only."
        );
    }
    evidence::verify_veto(&before, &after, &src_packets, &dst_packets, variant);
    ok(check());
    assert!(fixture::bytes(&src.file).unwrap() == original);
    println!(
        "Synthetic only: source bytes and pinned stat unchanged; reviewed input, NOOP output, no release."
    );
}
