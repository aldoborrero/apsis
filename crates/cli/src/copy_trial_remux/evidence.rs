//! Supplement the manifest with bounded packet observations. No packet bytes
//! logged; no stream ordinal is compared across snapshots. Even exact matches
//! cannot attest to cues, EBML layout or unsupported container objects.
use super::*;
use apsis_engine::media::{
    languages,
    model::{DiffState, ProofLimit},
};
use serde::Deserialize;

#[path = "audit.rs"]
mod audit;
#[path = "timing.rs"]
mod timing;
pub(super) use timing::explain;

#[derive(Deserialize)]
struct Packet {
    stream_index: u32,
    pts: i64,
    dts: i64,
    duration: u64,
    size: String,
    data_hash: String,
    #[serde(default)]
    side_data_list: Vec<serde_json::Value>,
}
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Row {
    Packet(Packet),
    Frame {
        stream_index: u32,
        pts: i64,
        duration: u64,
        nb_samples: Option<u32>,
    },
}
#[derive(Deserialize)]
struct Document {
    packets_and_frames: Vec<Row>,
}
#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct Observation {
    clock: String,
    times: Vec<(i64, i64, u64)>,
    payloads: Vec<(u64, String)>,
    frames: Vec<(i64, u64, Option<u32>)>,
}
pub(super) type Packets = BTreeMap<TrackUid, Observation>;

pub(super) async fn packets(f: &File, inv: &Inventory) -> Result<Packets, Error> {
    let stable = || {
        let m = f.metadata().map_err(|_| Error::SourceChanged)?;
        (identity(&m) == inv.source)
            .then_some(())
            .ok_or(Error::SourceChanged)
    };
    stable()?;
    if inv.tracks.len() != 3 || !inv.blockers.is_empty() {
        return Err(Error::Input);
    }
    let p = Tool::FixtureAudio.path()?.with_file_name("ffprobe");
    let mut c = limited(p)?;
    c.args([
        "-v",
        "error",
        "-threads",
        "1",
        "-protocol_whitelist",
        "file",
        "-format_whitelist",
        "matroska,webm",
        "-print_format",
        "json",
        "-show_packets",
        "-show_frames",
        "-show_data_hash",
        "sha256",
        "-show_entries",
        "packet=stream_index,pts,dts,duration,size,data_hash:packet_side_data=side_data_type,skip_samples,discard_padding:frame=stream_index,pts,duration,nb_samples",
        "-i",
        "/proc/self/fd/0",
    ])
    .stdin(f.try_clone().map_err(|_| Error::Input)?);
    let (json, _) = probe::capture(c, Some(0)).await?;
    stable()?;
    if json.len() > 128 << 10 {
        return Err(Error::ProbeLimit);
    }
    index_packets(
        inv,
        serde_json::from_slice(&json).map_err(|_| Error::MediaMetadata)?,
    )
}

fn index_packets(inv: &Inventory, doc: Document) -> Result<Packets, Error> {
    if doc.packets_and_frames.is_empty() || doc.packets_and_frames.len() > 128 {
        return Err(Error::Input);
    }
    let mut indices = BTreeMap::new();
    let mut result = BTreeMap::new();
    for t in &inv.tracks {
        let Mapping::Unique { global_index, .. } = t.mapping else {
            return Err(Error::Input);
        };
        let uid = t.uid.ok_or(Error::Input)?;
        let stream = inv
            .streams
            .iter()
            .find(|s| s.global_index == Some(global_index))
            .ok_or(Error::Input)?;
        let clock = stream
            .ffprobe
            .0
            .get("time_base")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .ok_or(Error::Input)?
            .to_owned();
        if indices.insert(global_index, uid).is_some()
            || result
                .insert(
                    uid,
                    Observation {
                        clock,
                        ..Default::default()
                    },
                )
                .is_some()
        {
            return Err(Error::Input);
        }
    }
    for item in doc.packets_and_frames {
        let p = match item {
            Row::Frame {
                stream_index,
                pts,
                duration,
                nb_samples,
            } => {
                result
                    .get_mut(indices.get(&stream_index).ok_or(Error::Input)?)
                    .ok_or(Error::Input)?
                    .frames
                    .push((pts, duration, nb_samples));
                continue;
            }
            Row::Packet(p) => p,
        };
        if !p.side_data_list.is_empty() {
            return Err(Error::MediaMetadata);
        }
        let row = result
            .get_mut(indices.get(&p.stream_index).ok_or(Error::Input)?)
            .ok_or(Error::Input)?;
        if !p
            .data_hash
            .strip_prefix("SHA256:")
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err(Error::MediaMetadata);
        }
        let size = p
            .size
            .parse::<u64>()
            .ok()
            .filter(|n| (1..=CAP).contains(n))
            .ok_or(Error::Input)?;
        row.times.push((p.pts, p.dts, p.duration));
        row.payloads.push((size, p.data_hash));
    }
    if result
        .values()
        .any(|r| r.times.is_empty() || r.frames.is_empty())
    {
        return Err(Error::Input);
    }
    Ok(result)
}

/// Diagnosis only; there is deliberately no `Proven` variant. A projection
/// of Matroska packets does not establish absolute preservation of the file.
fn veto(diff: &apsis_engine::media::model::ManifestDiff, a: &Packets, b: &Packets) -> NotProven {
    if diff.state == DiffState::Indeterminate || !diff.blockers.is_empty() {
        return NotProven::InventoryBlocked;
    }
    if a.is_empty() || b.is_empty() {
        return NotProven::NoContentEvidence;
    }
    if a != b {
        return NotProven::ContentDifference;
    }
    if diff.state == DiffState::Different {
        return NotProven::MetadataDifference;
    }
    // Even when these particular checks match, no verifier here binds all
    // raw sections and cues to the reordered output. Never release the file.
    NotProven::UnsupportedLayout
}

pub(super) fn verify_veto(
    before: &Manifest,
    after: &Manifest,
    a: &Packets,
    b: &Packets,
    variant: Variant,
) {
    let diff = preservation::compare(before, after);
    audit::all(&before.inventory, &after.inventory, &diff, variant);
    assert_eq!(veto(&diff, a, b), NotProven::MetadataDifference);
    assert_eq!(
        veto(&diff, a, &Packets::new()),
        NotProven::NoContentEvidence
    );
    assert_eq!(
        veto(&preservation::compare(before, before), a, a),
        NotProven::UnsupportedLayout
    );
    assert_eq!(diff.state, DiffState::Different);
    assert_eq!(diff.blockers, []);
    assert!(diff.unverified.contains(&ProofLimit::TimingAndCues));
    let field = |key| diff.differences.iter().any(|d| d.field == key);
    assert!(field("tracks.order"));
    for path in [
        "mkvmerge.container.properties.segment_uid",
        "mkvmerge.container.properties.date_utc",
        "mkvmerge.container.properties.date_local",
        "ffprobe.format.tags.creation_time",
    ] {
        assert_eq!(field(path), variant == Variant::Ordinary);
    }
    assert!(field("mkvmerge.container.properties.duration"));
    let duration = |m: &Manifest| {
        i128::from(
            m.inventory.mkvmerge.0["container"]["properties"]["duration"]
                .as_u64()
                .unwrap(),
        )
    };
    println!(
        "Observed container duration delta (ns): {}",
        duration(after) - duration(before)
    );
    assert_eq!(a.keys().collect::<Vec<_>>(), b.keys().collect::<Vec<_>>());
    let original = languages::analyze_languages(&before.inventory);
    let remuxed = languages::analyze_languages(&after.inventory);
    assert!(
        original.blockers.is_empty()
            && remuxed.blockers.is_empty()
            && original.by_uid == remuxed.by_uid
    );
    assert_eq!(original.by_uid[&ES].ietf.as_deref(), Some("es-MX"));
    assert_eq!(original.by_uid[&EN].ietf.as_deref(), Some("en-GB"));
    for (uid, expected) in a {
        let observed = &b[uid];
        assert!(
            expected.payloads == observed.payloads,
            "ordered packet payloads differ"
        );
        assert!(
            expected.clock == observed.clock && expected.times == observed.times,
            "packet clock or PTS/DTS/duration differs"
        );
    }
    assert!(
        !diff
            .differences
            .iter()
            .any(|d| d.field.starts_with("ffprobe.disposition.")
                || d.field.starts_with("mkvmerge.properties.flag_")
                || matches!(
                    d.field.as_str(),
                    "mkvmerge.properties.default_track"
                        | "mkvmerge.properties.enabled_track"
                        | "mkvmerge.properties.forced_track"
                ))
    );
    println!(
        "All 3 track UIDs retained; video slot fixed, audio swapped. Packet payload hashes, PTS/DTS/duration and clock match by UID ({} packets); regions and observed flags retained. Manifest differs: veto; cues and raw trees unproven.",
        a.values().map(|r| r.times.len()).sum::<usize>()
    );
}
