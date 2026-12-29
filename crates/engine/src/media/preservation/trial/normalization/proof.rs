use super::super::{self as trial, Input, Lane, Packet, Packets, Veto};
use super::{
    Fault, Lab, ensure,
    fixture::{Pair, Pin},
    guards::Guard,
};
use crate::media::{
    inventory::build_inventory,
    model::{Capture, Inventory, Part, Subject, TrackUid},
    reader::{self, TrackObservation},
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, os::unix::fs::FileExt};

pub(super) fn uid() -> TrackUid {
    TrackUid(1.try_into().unwrap())
}
pub(super) struct Observation {
    pub inv: Inventory,
    pub physical: TrackObservation,
}
impl Observation {
    pub(super) fn collect(pair: &Pair, pin: &Pin, g: &mut Guard, interrupt: Fault) -> Lab<Self> {
        let mk = g.capture(
            pair,
            pin,
            "mkvmerge",
            &["--output-charset", "UTF-8", "-J"],
            interrupt,
        )?;
        let ff = g.capture(
            pair,
            pin,
            "ffprobe",
            &[
                "-v",
                "error",
                "-protocol_whitelist",
                "file",
                "-format_whitelist",
                "matroska,webm",
                "-print_format",
                "json",
                "-show_streams",
                "-show_format",
                "-show_chapters",
                "-i",
            ],
            Fault::None,
        )?;
        let capture = |json| Capture {
            source: &pin.id,
            json,
        };
        let inv = build_inventory(capture(&mk), capture(&ff)).map_err(|_| Fault::Inventory)?;
        let physical = reader::read_observation(&pin.file, &pin.id, || g.tick().is_err())
            .map_err(|_| Fault::Inventory)?;
        pair.check()?;
        pin.check()?;
        ensure(
            inv.blockers.is_empty()
                && inv.tracks.len() == 1
                && inv.streams.len() == 1
                && physical.order() == [uid()]
                && physical.matches_inventory(&inv),
            Fault::Inventory,
        )?;
        Ok(Self { inv, physical })
    }
}
#[derive(Deserialize)]
struct Row {
    stream_index: u32,
    pts: i64,
    dts: i64,
    duration: i64,
    size: String,
    data_hash: String,
}
#[derive(Deserialize)]
struct Stream {
    index: u32,
    time_base: String,
    nb_read_packets: String,
}
#[derive(Deserialize)]
struct Probe {
    packets: Vec<Row>,
    streams: Vec<Stream>,
}
pub(super) fn packets(pair: &Pair, pin: &Pin, g: &mut Guard) -> Lab<Packets> {
    let entries = concat!(
        "stream=index,time_base,nb_read_packets:",
        "packet=stream_index,pts,dts,duration,size,data_hash"
    );
    let raw = g.capture(
        pair,
        pin,
        "ffprobe",
        &[
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-format_whitelist",
            "matroska,webm",
            "-of",
            "json",
            "-count_packets",
            "-show_packets",
            "-show_data_hash",
            "sha256",
            "-show_entries",
            entries,
            "-i",
        ],
        Fault::None,
    )?;
    let p: Probe = serde_json::from_str(&raw).map_err(|_| Fault::Packets)?;
    let [stream] = p.streams.as_slice() else {
        return Err(Fault::Packets);
    };
    ensure(
        stream.index == 0
            && stream.time_base == "1/1000"
            && stream.nb_read_packets == "5"
            && p.packets.len() == 5,
        Fault::Packets,
    )?;
    let mut rows = vec![];
    for (ordinal, row) in p.packets.into_iter().enumerate() {
        // Each pinned SimpleBlock has a 7-byte header and a 13-byte frame.
        let mut payload = vec![0; 13];
        let n = u32::try_from(ordinal).map_err(|_| Fault::Packets)?;
        pin.file
            .read_exact_at(&mut payload, 242 + 20 * u64::from(n))?;
        let pts = i64::from(n) * 20;
        ensure(
            row.stream_index == 0
                && row.size == "13"
                && (row.pts, row.dts, row.duration) == (pts, pts, 20)
                && row.data_hash == format!("SHA256:{:x}", Sha256::digest(&payload)),
            Fault::Packets,
        )?;
        rows.push(Packet {
            ordinal,
            payload,
            pts: Some(row.pts.into()),
            dts: Some(row.dts.into()),
            duration: Some(row.duration.into()),
        });
    }
    pair.check()?;
    Ok(Packets {
        source: pin.id.clone(),
        tracks: BTreeMap::from([(
            uid(),
            Lane {
                count: 5,
                first: 0,
                end: 100,
                base: (1, 1000),
                rows,
            },
        )]),
    })
}

pub(super) fn preserve(
    pair: &Pair,
    before: (&Observation, &Packets),
    after: (&Observation, &Packets),
    g: &Guard,
    outcome: &mut super::Report,
) -> Lab<()> {
    let a = Input {
        file: &pair.source.file,
        inventory: &before.0.inv,
        packets: Some(before.1),
    };
    let b = Input {
        file: &pair.copy.file,
        inventory: &after.0.inv,
        packets: Some(after.1),
    };
    let report = trial::assess_with(
        a,
        b,
        2,
        || g.tick().is_err(),
        |r, cancel| {
            // The general 009 comparator supports same-width replacements only.
            // Here the entire before/after envelope is pinned, including size
            // headers, the exact Segment Void and every opaque byte.
            pair.check().map_err(|_| Veto::Source)?;
            let (old, left) = trial::read(a, cancel)?;
            let (new, right) = trial::read(b, cancel)?;
            if old != before.0.physical
                || new != after.0.physical
                || old.order() != new.order()
                || !left.positions.is_empty()
                || !right.positions.is_empty()
                || left.padding.as_slice() != std::slice::from_ref(&(206..225))
                || right.padding.as_slice() != std::slice::from_ref(&(217..225))
            {
                return Err(Veto::Structure);
            }
            r.structural.push(trial::Structural::Padding {
                before: left.padding,
                after: right.padding,
            });
            let changes = &r.metadata.differences;
            if changes.len() != 3 {
                return Err(Veto::Expectation);
            }
            for (subject, section, field, from, to) in [
                (
                    Subject::Track(uid()),
                    "properties",
                    "track_name",
                    Some("FLAC"),
                    "Japanese",
                ),
                (
                    Subject::Track(uid()),
                    "properties",
                    "language_ietf",
                    None,
                    "ja",
                ),
                (
                    Subject::Stream(uid()),
                    "tags",
                    "title",
                    Some("FLAC"),
                    "Japanese",
                ),
            ] {
                let index = changes
                    .iter()
                    .position(|d| {
                        d.subject == subject
                            && d.path == [Part::Field(section), Part::Field(field)]
                            && d.old == from.map(serde_json::Value::from).as_ref()
                            && d.new == Some(&serde_json::Value::from(to))
                    })
                    .ok_or(Veto::Expectation)?;
                r.requested.insert(index);
            }
            Ok(())
        },
    );
    if report.requested.len() == 3 {
        outcome.observed = Some(super::Delta::TitleAndIetf);
    }
    outcome.duration_delta_ns = report.duration_delta_ns;
    outcome.changed_packets = report.changed_packets.get(&uid()).copied();
    outcome.vetoes = report.vetoes;
    ensure(
        outcome.vetoes.is_empty()
            && outcome.observed.is_some()
            && outcome.duration_delta_ns == Some(0)
            && outcome.changed_packets == Some(0),
        Fault::Preservation,
    )
}
