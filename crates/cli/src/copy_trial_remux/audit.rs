//! Record *every* structured manifest difference without printing media values,
//! UIDs, or open-ended tag names. An unknown field fails instead of disappearing.
use super::{EN, ES, VID};
use apsis_engine::media::model::ManifestDiff;

fn category(field: &str) -> Option<&'static str> {
    Some(match field {
        "tracks.order" => "requested_order",
        "ffprobe.index"
        | "mapping.global_index"
        | "mapping.type_index"
        | "mkvmerge_id"
        | "mkvmerge.id"
        | "mkvmerge.properties.number" => "local_address",
        "mkvmerge.track_tags[0].track_id" => "tag_target_address",
        "mkvmerge.container.properties.segment_uid"
        | "mkvmerge.container.properties.date_utc"
        | "mkvmerge.container.properties.date_local"
        | "ffprobe.format.tags.creation_time" => "segment_identity_or_date",
        "mkvmerge.container.properties.duration" | "ffprobe.format.duration" => {
            "container_duration"
        }
        "ffprobe.format.bit_rate" | "ffprobe.format.size" => "format_measurement",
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
        | "mkvmerge.properties.tag__statistics_writing_date_utc" => "statistics_tag",
        _ => return None,
    })
}

pub(super) fn all(diff: &ManifestDiff) {
    println!(
        "Manifest audit: {} differences; no values or raw identifiers logged",
        diff.differences.len()
    );
    for d in &diff.differences {
        let owner = match d.uid {
            None => "container",
            Some(ES) => "audio-es",
            Some(EN) => "audio-en",
            Some(VID) => "video",
            Some(_) => panic!("unexpected track identity"),
        };
        let class = category(&d.field).expect("unexpected manifest field: veto, not safe to log");
        println!("delta {owner} {:?} {class} {}", d.change, d.field);
    }
}
