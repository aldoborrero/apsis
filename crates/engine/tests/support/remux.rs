//! Test support only. Interpret a raw preservation diff for D2b's total audio
//! permutation. A class explains an observation; none is a release verdict.
use std::collections::BTreeSet;

use apsis_engine::{
    media::model::{Change, Difference, Inventory, Mapping, TrackKind, TrackUid},
    plan::policy::Operation,
};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Class {
    RequestedOrder,
    LocalAddress,
    TagAddress(TrackUid),
    SegmentTiming,
    FormatMeasurement,
    AddedStatistic,
    SegmentIdentity,
    RequiredStreamCopy,
    OutsideIntent,
    Unverified,
}

/// The exact *local addressing dialect of the generated specimen*. This is not
/// a rule equating Matroska numbers, MKV input ids and FF stream indexes in
/// arbitrary files. Each capture must explain its own addresses from scratch.
fn ordered(inv: &Inventory) -> Option<Vec<TrackUid>> {
    if !inv.blockers.is_empty() || inv.tracks.len() != 3 || inv.streams.len() != 3 {
        return None;
    }
    let mut ids = Vec::new();
    for (i, t) in inv.tracks.iter().enumerate() {
        let uid = t.uid?;
        let local = u32::try_from(i).ok()?;
        let type_index =
            u32::try_from(inv.tracks[..i].iter().filter(|s| s.kind == t.kind).count()).ok()?;
        let stream = &inv.streams[i];
        if ids.contains(&uid)
            || t.mapping
                != (Mapping::Unique {
                    global_index: local,
                    type_index,
                })
            || t.mkvmerge_id != Some(local)
            || t.mkvmerge.0.get("id")?.as_u64()? != u64::from(local)
            || t.mkvmerge.0.get("properties")?["number"].as_u64()? != u64::from(local) + 1
            || t.mkvmerge.0.get("properties")?["uid"].as_u64()? != uid.0.get()
            || stream.global_index != Some(local)
            || stream.kind != t.kind
            || stream.ffprobe.0.get("index")?.as_u64()? != u64::from(local)
        {
            return None;
        }
        ids.push(uid);
    }
    Some(ids)
}

fn tag_owner(inv: &Inventory) -> Option<TrackUid> {
    let [tag] = inv.mkvmerge.0.get("track_tags")?.as_array()?.as_slice() else {
        return None;
    };
    if tag["num_entries"].as_u64()? != 1 {
        return None;
    }
    let id = u32::try_from(tag["track_id"].as_u64()?).ok()?;
    inv.tracks.iter().find(|t| t.mkvmerge_id == Some(id))?.uid
}

pub(super) struct Scope {
    moved: BTreeSet<TrackUid>,
    tracks: BTreeSet<TrackUid>,
    tag: Option<TrackUid>,
}
impl Scope {
    pub(super) fn permutation(
        before: &Inventory,
        after: &Inventory,
        requested: &[TrackUid],
    ) -> Option<Self> {
        let a = ordered(before)?;
        let b = ordered(after)?;
        let tracks: BTreeSet<_> = a.iter().copied().collect();
        if a == b || b != requested || tracks != b.iter().copied().collect() {
            return None;
        }
        let mut moved = BTreeSet::new();
        for (i, id) in a.iter().enumerate() {
            let j = b.iter().position(|v| v == id)?;
            if before.tracks[i].kind != after.tracks[j].kind {
                return None;
            }
            if i != j {
                if before.tracks[i].kind != TrackKind::Audio {
                    return None;
                }
                moved.insert(*id);
            }
        }
        let tag = tag_owner(before).filter(|id| Some(*id) == tag_owner(after));
        Some(Self { moved, tracks, tag })
    }
}

/// Closed projection of RFC 9559 §8 for *reported* fields in this specimen.
/// Missing from this table does not mean mutable, or physically absent.
pub(super) fn classify(op: Operation, scope: &Scope, d: &Difference) -> Class {
    use Class::*;
    if op != Operation::Remux {
        return OutsideIntent;
    }
    let field = d.field.as_str();
    match (d.uid, d.change, field) {
        (None, Change::Changed, "tracks.order") => RequestedOrder,
        (None, Change::Changed, "mkvmerge.track_tags[0].track_id") => {
            scope.tag.map_or(Unverified, TagAddress)
        }
        (
            None,
            Change::Changed,
            "mkvmerge.container.properties.duration" | "ffprobe.format.duration",
        ) => SegmentTiming,
        (None, Change::Changed, "ffprobe.format.bit_rate" | "ffprobe.format.size") => {
            FormatMeasurement
        }
        (
            None,
            _,
            "mkvmerge.container.properties.segment_uid"
            | "mkvmerge.container.properties.date_utc"
            | "mkvmerge.container.properties.date_local"
            | "ffprobe.format.tags.creation_time",
        ) => SegmentIdentity,
        (
            Some(uid),
            Change::Changed,
            "ffprobe.index"
            | "mapping.global_index"
            | "mapping.type_index"
            | "mkvmerge_id"
            | "mkvmerge.id"
            | "mkvmerge.properties.number",
        ) if scope.moved.contains(&uid) => LocalAddress,
        (
            Some(uid),
            _,
            "kind"
            | "mkvmerge.type"
            | "mkvmerge.properties.uid"
            | "mkvmerge.properties.codec_id"
            | "mkvmerge.properties.codec_private_data"
            | "mkvmerge.properties.default_duration"
            | "mkvmerge.properties.audio_sampling_frequency"
            | "mkvmerge.properties.audio_channels"
            | "mkvmerge.properties.audio_bits_per_sample"
            | "mkvmerge.properties.pixel_dimensions"
            | "mkvmerge.properties.display_dimensions"
            | "mkvmerge.properties.codec_delay"
            | "mkvmerge.properties.seek_pre_roll",
        ) if scope.tracks.contains(&uid) => RequiredStreamCopy,
        (
            Some(uid),
            Change::Added,
            "ffprobe.tags.BPS"
            | "ffprobe.tags.DURATION"
            | "ffprobe.tags.NUMBER_OF_BYTES"
            | "ffprobe.tags.NUMBER_OF_FRAMES"
            | "ffprobe.tags._STATISTICS_TAGS"
            | "ffprobe.tags._STATISTICS_WRITING_APP"
            | "ffprobe.tags._STATISTICS_WRITING_DATE_UTC"
            | "mkvmerge.properties.tag_bps"
            | "mkvmerge.properties.tag_duration"
            | "mkvmerge.properties.tag_number_of_bytes"
            | "mkvmerge.properties.tag_number_of_frames"
            | "mkvmerge.properties.tag__statistics_tags"
            | "mkvmerge.properties.tag__statistics_writing_app"
            | "mkvmerge.properties.tag__statistics_writing_date_utc",
        ) if scope.tracks.contains(&uid) => AddedStatistic,
        // Flags and language might not be stream-copy-marked but a reorder did
        // not request changing them. For all other paths retain the raw veto.
        (
            Some(uid),
            _,
            "mkvmerge.properties.language"
            | "mkvmerge.properties.language_ietf"
            | "mkvmerge.properties.track_name"
            | "mkvmerge.properties.default_track"
            | "mkvmerge.properties.enabled_track"
            | "mkvmerge.properties.forced_track"
            | "mkvmerge.properties.flag_commentary"
            | "mkvmerge.properties.flag_original"
            | "mkvmerge.properties.flag_hearing_impaired"
            | "mkvmerge.properties.flag_visual_impaired"
            | "mkvmerge.properties.flag_text_descriptions",
        ) if scope.tracks.contains(&uid) => OutsideIntent,
        _ => Unverified,
    }
}
