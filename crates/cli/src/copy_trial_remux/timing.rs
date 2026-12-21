//! Exact integer witnesses for this fixture only. In particular, a duration
//! calculation is not an allowance to change Segment Info or author new tags.
use super::*;

fn integer(v: &serde_json::Value) -> Option<u64> {
    v.as_str()?.parse().ok()
}

/// Count decoded samples separately from the compressed packet observation.
/// Both decoders use the track's reported clock; this check does not claim an
/// independent clock source, encoder delay, or bit-exact decoded audio.
fn endpoint(row: &Observation, hz: Option<u64>) -> Option<(u64, u64)> {
    if row.clock != "1/1000" || row.frames.len() != row.times.len() || row.frames.is_empty() {
        return None;
    }
    let mut end = 0u64;
    let mut total = 0u64;
    for (&(pts, dts, duration), &(frame_pts, frame_duration, samples)) in
        row.times.iter().zip(&row.frames)
    {
        if u64::try_from(pts).ok()? != end
            || pts != dts
            || frame_pts != pts
            || duration == 0
            || frame_duration != duration
        {
            return None;
        }
        match (hz, samples) {
            (None, None) => (),
            (Some(rate), Some(n))
                if rate != 0 && duration.checked_mul(rate)? == u64::from(n) * 1000 =>
            {
                total = total.checked_add(u64::from(n))?;
            }
            _ => return None,
        }
        end = end.checked_add(duration)?;
    }
    Some((end, total))
}

fn snapshot(
    inv: &Inventory,
    packets: &Packets,
    ticks: u16,
    output: bool,
) -> BTreeMap<TrackUid, u64> {
    let lane = if output { "remux" } else { "source" };
    let mut ends = BTreeMap::new();
    let ff = &inv.ffprobe.0["format"];
    let size = integer(&ff["size"]).unwrap();
    assert_eq!(size, inv.source.size);
    let bitrate = size * 8_000 / u64::from(ticks);
    assert_eq!(integer(&ff["bit_rate"]), Some(bitrate));
    assert_eq!(ff["duration"].as_str().unwrap(), format!("0.{ticks:03}000"));
    println!(
        "{lane}: segment={ticks} ticks scale=1000000ns size={size} bytes FF bitrate={bitrate} b/s (integer quotient)"
    );
    for t in &inv.tracks {
        let uid = t.uid.unwrap();
        let (label, hz, default_ns, expected_end, expected_samples) = match uid {
            EN => ("FLAC", Some(48000), 96_000_000, 250, 12000),
            ES => ("AC3", Some(48000), 32_000_000, 256, 12288),
            VID => ("VP8", None, 100_000_000, 300, 0),
            _ => panic!("unknown synthetic track"),
        };
        let props = &t.mkvmerge.0["properties"];
        assert_eq!(props["default_duration"].as_u64(), Some(default_ns));
        assert_eq!(props["audio_sampling_frequency"].as_u64(), hz);
        let Mapping::Unique { global_index, .. } = t.mapping else {
            panic!("stream not bound")
        };
        let ff = &inv
            .streams
            .iter()
            .find(|s| s.global_index == Some(global_index))
            .unwrap()
            .ffprobe
            .0;
        assert_eq!(ff.get("sample_rate").and_then(integer), hz);
        let row = &packets[&uid];
        let (end, samples) =
            endpoint(row, hz).expect("contiguous packet/frame clock and exact samples");
        assert_eq!((end, samples), (expected_end, expected_samples));
        let (pts, dts, dur) = row.times.last().unwrap();
        let bytes: u64 = row.payloads.iter().map(|p| p.0).sum();
        println!(
            "{lane} {label}: time_base={} packets(pts,dts,dur)={:?}; frames(pts,dur,nb_samples)={:?}; last={pts}/{dts}+{dur} end={end}ms default={default_ns}ns Hz={hz:?} samples={samples} payload_bytes={bytes} packet_side_data=none",
            row.clock, row.times, row.frames
        );
        if output {
            let tags = &ff["tags"];
            for (mk, ff_name, value) in [
                ("tag_number_of_bytes", "NUMBER_OF_BYTES", bytes.to_string()),
                (
                    "tag_number_of_frames",
                    "NUMBER_OF_FRAMES",
                    row.frames.len().to_string(),
                ),
                (
                    "tag_duration",
                    "DURATION",
                    format!("00:00:00.{:09}", end * 1_000_000),
                ),
                ("tag_bps", "BPS", (bytes * 8000 / end).to_string()),
            ] {
                assert_eq!(props[mk].as_str(), Some(value.as_str()));
                assert_eq!(tags[ff_name].as_str(), Some(value.as_str()));
            }
            for (mk, ff_name) in [
                ("tag__statistics_tags", "_STATISTICS_TAGS"),
                ("tag__statistics_writing_app", "_STATISTICS_WRITING_APP"),
                (
                    "tag__statistics_writing_date_utc",
                    "_STATISTICS_WRITING_DATE_UTC",
                ),
            ] {
                let a = props[mk].as_str().filter(|v| !v.is_empty()).unwrap();
                assert_eq!(tags[ff_name].as_str(), Some(a)); // mirror, not provenance
            }
        }
        assert!(ends.insert(uid, end).is_none());
    }
    ends
}

pub(in super::super) fn explain(
    before: &Manifest,
    after: &Manifest,
    a: &Packets,
    b: &Packets,
    ticks: (u16, u16),
) {
    assert_eq!(ticks, (256, 300));
    let old = snapshot(&before.inventory, a, ticks.0, false);
    let new = snapshot(&after.inventory, b, ticks.1, true);
    assert_eq!(old, new);
    assert_eq!(u64::from(ticks.0), old[&ES]);
    assert_eq!(u64::from(ticks.1), *new.values().max().unwrap());
    assert_eq!(new[&VID] - old[&ES], 44);
    // One tick or one sample on the last FLAC frame is not 'close enough'.
    let mut bad = a[&EN].clone();
    bad.frames.last_mut().unwrap().2 = Some(2785);
    assert!(endpoint(&bad, Some(48000)).is_none());
    let mut bad = b.clone();
    bad.get_mut(&VID).unwrap().times.last_mut().unwrap().2 -= 1;
    assert_eq!(
        veto(&preservation::compare(before, after), a, &bad),
        NotProven::ContentDifference
    );
    println!(
        "256ms equals AC3 end; 300ms equals VP8/max end; difference=44ms. AC3 decoder yields 288 more samples than the 12000-sample authored input (=6ms); placement/encoder priming not proven."
    );
}
