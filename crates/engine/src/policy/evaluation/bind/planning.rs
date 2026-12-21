//! Project only bounded, verified observations. Nothing here selects a target.
use super::{
    BTreeMap, Bindings, BlockCode, Fact, Gate, Inventory, NativeChecks, Row, Stream, Track,
    TrackKind, TrackUid, Value, bit_pair, complete_role_observation, props,
};
use crate::{
    plan::policy::{PlanEvidence, VideoEvidence},
    policy::InputVideoCodec,
};

fn video(t: &Track, s: &Stream, names: &[String]) -> VideoEvidence {
    let ff = &s.ffprobe.0;
    let codec = ff
        .get("codec_name")
        .and_then(Value::as_str)
        .and_then(InputVideoCodec::observed);
    // A codec match alone does not identify an ordinary encode candidate.
    // Even this gate is NOT a certificate of SDR or output preservation.
    let ordinary = complete_role_observation(t, s)
        && matches!(bit_pair(t, s, "default_track", "default"), Fact::Known(_))
        // Do not overlook MKV-only mastering metadata, stereo/alpha modes or
        // future properties just because FF did not report matching side data.
        && props(t).as_object().is_some_and(|p| p.keys().all(|k| k.starts_with("flag_") || matches!(k.as_str(), "uid" | "number" | "codec_id" | "codec_private_length" | "track_name" | "language" | "language_ietf" | "enabled_track" | "forced_track" | "default_track" | "default_duration" | "pixel_dimensions" | "display_dimensions" | "color_transfer_characteristics")))
        && ff["disposition"].as_object().is_some_and(|d| {
            d.iter()
                .all(|(k, v)| k == "default" || v.as_u64() == Some(0))
        })
        && ff
            .get("side_data_list")
            .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty))
        && ["attached_pic", "dub", "lyrics", "karaoke"].iter().all(|k| ff["disposition"][k].as_u64() == Some(0))
        && ff.get("color_transfer").and_then(Value::as_str) == Some("bt709")
        && props(t)["color_transfer_characteristics"].as_u64() == Some(1)
        && names.iter().all(String::is_empty);
    VideoEvidence { codec, ordinary }
}

pub(super) fn project(
    inv: &Inventory,
    view: &Bindings<'_>,
    rows: &BTreeMap<TrackUid, Row>,
    names: &BTreeMap<TrackUid, Vec<String>>,
    native: &BTreeMap<TrackUid, NativeChecks>,
) -> Result<PlanEvidence, BlockCode> {
    let mut audio = Vec::new();
    let mut videos = BTreeMap::new();
    let mut ordinary_audio = true;
    let mut defaults = 0;
    let mut all = Vec::new();
    // Corroborate order *after* joining identities. Array positions never identify tracks.
    for t in &inv.tracks {
        let uid = t.uid.ok_or(BlockCode::IncompleteJoin)?;
        let stream = &view.streams[&uid];
        all.push(uid);
        if t.kind == TrackKind::Audio {
            audio.push(uid);
            ordinary_audio &= matches!(rows[&uid].gate, Gate::Eligible);
            // A schema default is not an explicitly designated audio default.
            ordinary_audio &= native.get(&uid).is_none_or(|c| c.default.is_some());
            defaults +=
                usize::from(bit_pair(t, stream, "default_track", "default") == Fact::Known(true));
        } else if t.kind == TrackKind::Video {
            let mut observed = video(t, stream, &names[&uid]);
            observed.ordinary &= native.get(&uid).is_none_or(|c| c.ordinary_candidate);
            videos.insert(uid, observed);
        }
    }
    let order_verified = audio
        .windows(2)
        .all(|pair| rows[&pair[0]].index < rows[&pair[1]].index);
    let extra_sections = !view.unattributed.is_empty()
        || ["attachments", "chapters", "global_tags", "track_tags"]
            .iter()
            .any(|k| {
                inv.mkvmerge
                    .0
                    .get(*k)
                    .and_then(Value::as_array)
                    .is_some_and(|v| !v.is_empty())
            });
    // This first coverage slice cannot contain a duplicate language group or
    // unresolved/special subtitle. Do not select one audio out of a larger set.
    let joint_audio = match audio.as_slice() {
        [uid]
            if all.len() == videos.len() + 1
                && native.len() == all.len()
                && native.values().all(|c| c.consistent)
                && matches!(rows[uid].gate, Gate::Eligible | Gate::CompareOnly) =>
        {
            native[uid]
                .declarations
                .as_ref()
                .filter(|d| d.name.is_some() || names[uid].is_empty())
                .map(|d| (*uid, d.clone()))
        }
        _ => None,
    };
    Ok(PlanEvidence {
        joint_audio: match joint_audio {
            Some((uid, d)) => crate::media::execution::AudioSlice::Bound(uid, d),
            None if native.is_empty() => crate::media::execution::AudioSlice::CaptureOnly,
            None => crate::media::execution::AudioSlice::Unverified,
        },
        identity: inv.source.clone(),
        all,
        audio,
        order_verified,
        ordinary_audio,
        declared_defaults: defaults,
        videos,
        extra_sections,
    })
}
