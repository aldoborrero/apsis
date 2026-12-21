//! Disposable CPU codec assay, not an executor for `PolicyPlan`. No output handle or
//! pathname crosses the assay boundary. There is intentionally no success-to-apply path.
use std::process::Stdio;

use apsis_engine::{
    ffmpeg::FfmpegCommand,
    media::model::{Change, ManifestDiff, Mapping, TrackKind, TrackUid},
    plan::policy::PolicyPlan,
    policy::{CompiledPolicy, LibraryId, compile_policy},
};

use super::*;
use crate::media::{build_inventory, observe_pinned};

#[path = "copy_trial_encoding/assemble.rs"]
mod assemble;
#[path = "copy_trial_encoding/fixture.rs"]
mod fixture;
#[path = "copy_trial_encoding/negatives.rs"]
mod negatives;
#[path = "copy_trial_encoding/witness.rs"]
mod witness;

use fixture::{Flavor, Specimen};

const CONFIG: &[u8] = b"policy_version=1\n[libraries]\nx='lab'\n[profiles.lab]\nvideo={kind='encode_if_needed',codec='av1',skip_codecs=[]}\n";
const VIDEO: TrackUid = TrackUid(std::num::NonZeroU64::new(701).unwrap());
const AUDIO: TrackUid = TrackUid(std::num::NonZeroU64::new(709).unwrap());
const CAP: u64 = 1 << 20;

fn scratch() -> Result<File, Error> {
    anonymous_file(PrivateDir::new().map_err(|_| Error::Internal)?)
}

fn parent_fd(f: &File) -> String {
    format!("/proc/{}/fd/{}", std::process::id(), f.as_raw_fd())
}

fn limited(tool: PathBuf) -> Result<Command, Error> {
    let mut c = Command::new(Tool::Limit.path()?);
    c.args([
        "--core=0:0",
        "--cpu=10:10",
        &format!("--fsize={CAP}:{CAP}"),
        "--",
    ])
    .arg(tool)
    .stdin(Stdio::null())
    .current_dir("/")
    .env_clear()
    .env("LC_ALL", "C.UTF-8")
    .env("HOME", "/dev/null")
    .env("TMPDIR", "/dev/null")
    .env("XDG_CONFIG_HOME", "/dev/null");
    Ok(c)
}

async fn silent(c: Command) -> Result<(), Error> {
    let (stdout, _) = probe::capture(c, Some(0)).await?;
    stdout.is_empty().then_some(()).ok_or(Error::MediaFailed)
}

struct Snapshot {
    manifest: Manifest,
    plan: PolicyPlan,
}
async fn snapshot(
    file: &File,
    id: &SourceIdentity,
    check: impl Fn() -> Result<(), Error>,
    policy: &CompiledPolicy,
    lib: &LibraryId,
) -> Result<Snapshot, Error> {
    observe_pinned(file, id, check, |m, f| {
        Ok(Snapshot {
            manifest: preservation::manifest(build_inventory(m, f)?),
            plan: policy
                .plan_captures(lib, m, f)
                .map_err(|_| Error::Internal)?,
        })
    })
    .await
}

/// Corroborate the exact fixture recipe, not a way to classify arbitrary SDR media.
/// Even a match does not turn a policy review into authority. Unknown inputs cannot
/// instantiate Specimen, and no new maps are inferred for unexpected objects.
fn exact_recipe(inv: &Inventory) -> bool {
    let ([v, a], [vs, aus]) = (inv.tracks.as_slice(), inv.streams.as_slice()) else {
        return false;
    };
    let (Some(vp), Some(ap)) = (
        v.mkvmerge.0.get("properties"),
        a.mkvmerge.0.get("properties"),
    ) else {
        return false;
    };
    let text = |obj: &serde_json::Map<String, serde_json::Value>, k: &str, expected: &str| {
        obj.get(k).and_then(serde_json::Value::as_str) == Some(expected)
    };
    let f = &vs.ffprobe.0;
    let unique = |i| Mapping::Unique {
        global_index: i,
        type_index: 0,
    };
    inv.blockers.is_empty()
        && v.uid == Some(VIDEO)
        && a.uid == Some(AUDIO)
        && v.kind == TrackKind::Video
        && a.kind == TrackKind::Audio
        && vs.kind == v.kind
        && aus.kind == a.kind
        && v.mapping == unique(0)
        && a.mapping == unique(1)
        && vs.global_index == Some(0)
        && aus.global_index == Some(1)
        && vp["codec_id"] == "V_VP8"
        && ap["codec_id"] == "A_FLAC"
        && text(f, "codec_name", "vp8")
        && text(&aus.ffprobe.0, "codec_name", "flac")
        && ["width", "height"]
            .iter()
            .all(|k| f.get(*k).and_then(serde_json::Value::as_u64) == Some(64))
        && text(f, "pix_fmt", "yuv420p")
        && text(f, "color_transfer", "bt709")
        && vp["color_transfer_characteristics"] == 1
        && !f.contains_key("side_data_list")
        && ap["language_ietf"] == "es-MX"
        && [vp, ap].into_iter().all(fixture::explicit_bits)
        && vp["flag_original"] == false
        && ap.get("flag_original").is_none()
        && fixture::expected_video_keys(vp)
        && ["attachments", "chapters", "global_tags", "track_tags"]
            .iter()
            .all(|k| {
                inv.mkvmerge
                    .0
                    .get(*k)
                    .and_then(serde_json::Value::as_array)
                    .is_some_and(Vec::is_empty)
            })
}

/// No source/plan/argv/destination from a caller. The two selectors below are
/// fixture constants independently checked against the engine's UID join.
async fn cpu_sample(src: &fixture::Pin<'_>, inv: &Inventory) -> Result<File, Error> {
    encode_streams(src, inv, Streams::VideoAndAudioCopy).await
}

#[derive(Clone, Copy)]
enum Streams {
    VideoOnly,
    VideoAndAudioCopy,
}

async fn encode_streams(
    src: &fixture::Pin<'_>,
    inv: &Inventory,
    streams: Streams,
) -> Result<File, Error> {
    src.check()?;
    if inv.source != src.source || !exact_recipe(inv) {
        return Err(Error::Input);
    }
    let out = scratch()?;
    let mut args = FfmpegCommand::new();
    args.add_input(
        "/proc/self/fd/0",
        &[
            ("v", "error".into()),
            ("cpucount", "1".into()),
            ("filter_threads", "1".into()),
            ("hwaccel", "none".into()),
            ("threads", "1".into()),
            ("protocol_whitelist", "file".into()),
            ("f", "matroska".into()),
        ],
    );
    let v = args.map_stream("0:v:0");
    args.set_codec(
        v,
        "libaom-av1",
        &[
            ("threads", "1".into()),
            ("crf", "0".into()),
            ("cpu-used", "8".into()),
            ("row-mt", "0".into()),
        ],
    );
    if let Streams::VideoAndAudioCopy = streams {
        let a = args.map_stream("0:a:0");
        args.set_codec(a, "copy", &[]);
    }
    args.add_output_args(
        &["-map_metadata", "0", "-map_chapters", "0", "-f", "matroska"].map(str::to_owned),
    );
    args.set_output(&parent_fd(&out));
    let mut c = limited(Tool::FixtureAudio.path()?)?;
    c.args(&args.build()[1..])
        .stdin(src.file.try_clone().map_err(|_| Error::Internal)?);
    let result = silent(c).await;
    src.check()?;
    result?;
    finish_output(out, &src.source)
}

fn finish_output(out: File, original: &SourceIdentity) -> Result<File, Error> {
    let m = out.metadata().map_err(|_| Error::Internal)?;
    if !m.is_file()
        || m.nlink() != 0
        || m.mode() & 0o7777 != 0o600
        || !(1..=CAP).contains(&m.len())
        || (m.dev(), m.ino()) == (original.device, original.inode)
    {
        return Err(Error::Internal);
    }
    let read = File::open(fd_path(&out)).map_err(|_| Error::Internal)?;
    if identity(&read.metadata().map_err(|_| Error::Internal)?) != identity(&m) {
        return Err(Error::SourceChanged);
    }
    drop(out);
    Ok(read)
}

fn changed_uid(d: &ManifestDiff, uid: TrackUid) -> bool {
    d.differences
        .iter()
        .any(|e| e.uid == Some(uid) && e.field == "tracks" && e.change == Change::Removed)
}

/// Explicitly a negative decision, including for two identical-looking probes.
/// No witness here verifies the entire segment's trees, cues, codec-specific
/// side data and all untouched `TrackEntry` bytes while excluding encoded video.
#[derive(Debug, PartialEq, Eq)]
enum OutputVeto {
    BlockedInventory,
    TrackIdentityLost,
    SampleDifference,
    UnprovenContainer,
}
fn output_veto(d: &ManifestDiff, w: &witness::Controls) -> OutputVeto {
    if !d.blockers.is_empty() {
        OutputVeto::BlockedInventory
    } else if changed_uid(d, VIDEO) || changed_uid(d, AUDIO) {
        OutputVeto::TrackIdentityLost
    } else if !w.same_audio_packets || !w.same_picture_timeline {
        OutputVeto::SampleDifference
    } else {
        OutputVeto::UnprovenContainer
    }
}

fn checked<T>(x: Result<T, Error>) -> T {
    x.unwrap_or_else(|e| panic!("{}", e.public().1))
}

#[tokio::test]
#[ignore = "private CPU assay only; pinned tools and Linux anonymous inodes required"]
async fn ordinary_codec_sample_is_not_a_validated_result() {
    let policy = compile_policy(CONFIG).unwrap();
    let lib = "x".to_owned().try_into().unwrap();
    let specimen = checked(Specimen::new(Flavor::Ordinary).await);
    let src = checked(specimen.pin());
    let original = fixture::bytes(&src.file);
    let before = checked(snapshot(&src.file, &src.source, || src.check(), &policy, &lib).await);
    let inv = &before.manifest.inventory;
    assert!(
        exact_recipe(inv),
        "fixture no longer fits the exact two-track recipe"
    );
    assert_eq!(before.plan.report().capability, "unverified");
    assert_eq!(
        before.plan.report().status,
        apsis_engine::plan::policy::Status::Review
    );
    assert!(
        before
            .plan
            .report()
            .reviews
            .iter()
            .any(|r| r.reason == "ordinary_video_unverified")
    );
    assert!(
        before
            .plan
            .desired()
            .is_some_and(|d| d.video.is_none() && d.audio_order.is_none() && d.titles.is_empty())
    );
    // Physical fixture opt-in only. Do not execute or reinterpret this abstention.
    assert!(before.plan.report().operation.is_none());
    let file = checked(cpu_sample(&src, inv).await);
    let id = identity(&file.metadata().unwrap());
    let check = || {
        src.check()?;
        let m = file.metadata().map_err(|_| Error::Internal)?;
        (identity(&m) == id && m.nlink() == 0)
            .then_some(())
            .ok_or(Error::SourceChanged)
    };
    let after = checked(snapshot(&file, &id, check, &policy, &lib).await);
    assert_eq!(before.plan.report().revision, after.plan.report().revision);
    let ai = &after.manifest.inventory;
    assert_eq!(ai.streams.len(), 2);
    assert_eq!(ai.streams[0].ffprobe.0["codec_name"], "av1");
    assert_eq!(ai.streams[1].ffprobe.0["codec_name"], "flac");
    assert_eq!(ai.streams[0].ffprobe.0["width"], 64);
    assert_eq!(ai.streams[0].ffprobe.0["height"], 64);
    // A changed/missing field in the ONLY audio output already refutes retention;
    // a matching one would NOT prove UID identity. FF default zero is not an
    // explicitly stored MKV false, and ISO Spanish is not the region es-MX.
    let p = &ai.tracks[1].mkvmerge.0["properties"];
    assert_ne!(p["language_ietf"], "es-MX");
    assert!(p.get("flag_commentary").is_none());
    assert!(
        after
            .plan
            .report()
            .reviews
            .iter()
            .any(|r| r.reason == "region_unconfirmed")
    );
    assert_eq!(after.plan.report().operation, None);
    for key in ["width", "height", "pix_fmt", "time_base", "color_transfer"] {
        assert_eq!(
            ai.streams[0].ffprobe.0[key], inv.streams[0].ffprobe.0[key],
            "{key}"
        );
    }
    let diff = preservation::compare(&before.manifest, &after.manifest);
    assert!(changed_uid(&diff, VIDEO) && changed_uid(&diff, AUDIO));
    assert!(
        diff.unverified
            .contains(&apsis_engine::media::model::ProofLimit::DynamicHdrMetadata)
    );
    let controls = checked(witness::compare(&src.file, &file).await);
    assert!(controls.same_picture_timeline && controls.same_audio_packets);
    assert_eq!(output_veto(&diff, &controls), OutputVeto::TrackIdentityLost);
    let self_diff = preservation::compare(&before.manifest, &before.manifest);
    assert_eq!(
        output_veto(&self_diff, &controls),
        OutputVeto::UnprovenContainer
    );
    checked(check());
    assert_eq!(fixture::bytes(&src.file), original);
    println!(
        "Synthetic sample VP8 -> AV1, FLAC copy: decoded video and audio packet controls passed. BOTH fixed TrackUIDs, an explicit flag and es-MX lost: output vetoed. Plan before {:?}/{:?}; replan {:?}/{:?}; no authority.",
        before.plan.report().status,
        before.plan.report().operation,
        after.plan.report().status,
        after.plan.report().operation
    );
}

#[tokio::test]
#[ignore = "private CPU negative controls, no encoded outputs"]
async fn rich_and_hdr_specimens_are_not_candidates() {
    let policy = compile_policy(CONFIG).unwrap();
    let lib = "x".to_owned().try_into().unwrap();
    for flavor in [Flavor::Auxiliary, Flavor::Pq] {
        let specimen = checked(Specimen::new(flavor).await);
        let src = checked(specimen.pin());
        let bytes = fixture::bytes(&src.file);
        let snap = checked(snapshot(&src.file, &src.source, || src.check(), &policy, &lib).await);
        let inv = &snap.manifest.inventory;
        if flavor == Flavor::Auxiliary {
            for k in ["attachments", "chapters", "global_tags"] {
                assert!(
                    inv.mkvmerge.0[k].as_array().is_some_and(|x| !x.is_empty()),
                    "missing {k}"
                );
            }
        } else {
            assert_eq!(inv.streams[0].ffprobe.0["color_transfer"], "smpte2084");
        }
        assert!(!exact_recipe(inv));
        assert!(matches!(cpu_sample(&src, inv).await, Err(Error::Input)));
        checked(src.check());
        assert_eq!(fixture::bytes(&src.file), bytes);
    }
}
