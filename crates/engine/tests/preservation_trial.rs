#![cfg(unix)]
//! Hand-authored evidence, not output of the comparison under test.
use apsis_engine::media::{model::*, preservation::trial::*};
use serde_json::{Value, json};
use std::{
    fs::{DirBuilder, File},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    sync::atomic::{AtomicUsize, Ordering},
};
fn uid(n: u64) -> TrackUid {
    TrackUid(n.try_into().unwrap())
}
fn element(id: u32, data: &[u8]) -> Vec<u8> {
    let mut out: Vec<_> = id
        .to_be_bytes()
        .into_iter()
        .skip_while(|b| *b == 0)
        .collect();
    out.extend((0x1000_0000 | u32::try_from(data.len()).unwrap()).to_be_bytes());
    out.extend(data);
    out
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    Normal,
    Relocated,
    Stale,
    Padding,
    Internal,
    Opaque,
    Crc,
    Duplicate,
    Unknown,
    Drift,
    AcrossCluster,
}
fn document(title: &str, layout: Layout) -> Vec<u8> {
    let mut tracks = vec![];
    for id in 1..=3u8 {
        tracks.extend(element(
            0xae,
            &[
                element(0x73c5, &[id]),
                element(0xd7, &[id]),
                element(0x83, &[if id == 3 { 1 } else { 2 }]),
                element(0x536e, if id == 1 { title.as_bytes() } else { b"old" }),
                element(0xec, &[u8::from(layout == Layout::Internal)]),
            ]
            .concat(),
        ));
    }
    let header = element(0x1a45_dfa3, &element(0x4282, b"matroska"));
    let seek = |offset: u32| {
        element(
            0x4dbb,
            &[
                element(0x53ab, &0x1549_a966u32.to_be_bytes()),
                element(0x53ac, &offset.to_be_bytes()),
            ]
            .concat(),
        )
    };
    let head = |offset| {
        element(
            0x114d_9b74,
            &if layout == Layout::Duplicate {
                [seek(offset), seek(offset)].concat()
            } else {
                seek(offset)
            },
        )
    };
    let padding = element(0xec, &[u8::from(layout == Layout::Padding)]);
    let duration = if layout == Layout::Drift {
        300_f64
    } else {
        256_f64
    };
    let info = element(0x1549_a966, &element(0x4489, &duration.to_be_bytes()));
    let position = head(0).len()
        + if layout == Layout::Relocated {
            padding.len()
        } else {
            0
        };
    let mut body = match layout {
        Layout::Crc => element(0xbf, &[0; 4]),
        Layout::Unknown => element(0xa1, &[]),
        _ => vec![],
    };
    body.extend(head(u32::try_from(position).unwrap()));
    if matches!(layout, Layout::Relocated | Layout::Stale) {
        body.extend(padding);
        body.extend(info);
    } else {
        body.extend(info);
        if layout != Layout::AcrossCluster {
            body.extend(padding);
        }
    }
    body.extend(element(0x1654_ae6b, &tracks));
    let mut cluster = element(0xe7, &[0]);
    for (track, count, duration) in [(1u8, 3u8, 80u16), (2, 8, 32), (3, 3, 100)] {
        for ordinal in 0..count {
            let [hi, lo] = (u16::from(ordinal) * duration).to_be_bytes();
            cluster.extend(element(
                0xa3,
                &[0x80 | track, hi, lo, 0x80, track - 1, ordinal],
            ));
        }
    }
    cluster.extend(element(0xec, &[u8::from(layout == Layout::Opaque)]));
    body.extend(element(0x1f43_b675, &cluster));
    if layout == Layout::AcrossCluster {
        body.extend(element(0xec, &[0]));
    }
    [header, element(0x1853_8067, &body)].concat()
}
struct Fixture {
    file: File,
    inv: Inventory,
    packets: Packets,
    path: std::path::PathBuf,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        std::fs::remove_file(self.path.join("fixture")).unwrap();
        std::fs::remove_dir(&self.path).unwrap();
    }
}
fn meta(v: &Value) -> Metadata {
    Metadata(v.as_object().unwrap().clone())
}
impl Fixture {
    fn new(title: &str, layout: Layout) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "apsis-009-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        DirBuilder::new().mode(0o700).create(&path).unwrap();
        let name = path.join("fixture");
        std::fs::write(&name, document(title, layout)).unwrap();
        let file = File::open(name).unwrap();
        let m = file.metadata().unwrap();
        let ns = |s: i64, n: i64| i128::from(s) * 1_000_000_000 + i128::from(n);
        let source = SourceIdentity {
            device: m.dev(),
            inode: m.ino(),
            size: m.len(),
            mtime_ns: ns(m.mtime(), m.mtime_nsec()),
            ctime_ns: ns(m.ctime(), m.ctime_nsec()),
        };
        let mut packets = Packets {
            source: source.clone(),
            tracks: std::collections::BTreeMap::new(),
        };
        let mut inv = Inventory {
            source,
            tracks: vec![],
            streams: vec![],
            blockers: vec![],
            mkvmerge: Metadata::default(),
            ffprobe: meta(&json!({"format":{"duration":"0.256000"}})),
        };
        for (i, count, len) in [(0u32, 3usize, 80i128), (1, 8, 32), (2, 3, 100)] {
            let id = uid(u64::from(i) + 1);
            let (kind, ty) = if i == 2 {
                (TrackKind::Video, "video")
            } else {
                (TrackKind::Audio, "audio")
            };
            let props = json!({"uid":i+1,"number":i+1,"track_name":if i==0{title}else{"old"}});
            inv.tracks.push(Track {
                uid: Some(id),
                kind,
                mkvmerge_id: Some(i),
                mapping: Mapping::Unique {
                    global_index: i,
                    type_index: i % 2,
                },
                mkvmerge: meta(&json!({"type":ty,"id":i,"properties":props})),
            });
            inv.streams.push(Stream {
                global_index: Some(i),
                kind,
                ffprobe: meta(&json!({"index":i,"codec_type":ty})),
            });
            let rows = (0..count)
                .map(|ordinal| {
                    let time = Some(i128::try_from(ordinal).unwrap() * len);
                    Packet {
                        ordinal,
                        payload: vec![u8::try_from(i).unwrap(), u8::try_from(ordinal).unwrap()],
                        pts: time,
                        dts: time,
                        duration: Some(len),
                    }
                })
                .collect();
            packets.tracks.insert(
                id,
                Lane {
                    count,
                    first: 0,
                    end: i128::try_from(count).unwrap() * len,
                    base: (1, 1000),
                    rows,
                },
            );
        }
        Self {
            file,
            inv,
            packets,
            path,
        }
    }
    fn input(&self) -> Input<'_> {
        Input {
            file: &self.file,
            inventory: &self.inv,
            packets: Some(&self.packets),
        }
    }
    fn change<'a>(&'a self, copy: &'a Self) -> Expected<'a> {
        let title = |f: &'a Self| Some(&f.inv.tracks[0].mkvmerge.0["properties"]["track_name"]);
        Expected {
            source: &self.inv.source,
            uid: uid(1),
            field: Field::Name,
            previous: title(self),
            target: title(copy),
        }
    }
    fn check<'a>(&'a self, copy: &'a Self) -> Assessment<'a> {
        assess(self.input(), copy.input(), &[self.change(copy)], || false)
    }
    fn lane(&mut self) -> &mut Lane {
        self.packets.tracks.get_mut(&uid(2)).unwrap()
    }
}
#[test]
fn exact_delta_and_sources() {
    let a = Fixture::new("old", Layout::Normal);
    let mut b = Fixture::new("new", Layout::Normal);
    let r = a.check(&b);
    assert!(r.vetoes.is_empty(), "{:?}", r.vetoes);
    assert_eq!(r.metadata.state, DiffState::Different);
    assert_eq!(r.requested.len(), 1);
    assert!(a.check(&a).vetoes.contains(&Veto::Source));
    let check = |changes: &[Expected<'_>]| {
        assess(a.input(), b.input(), changes, || false)
            .vetoes
            .contains(&Veto::Expectation)
    };
    assert!(check(&[]) && check(&[a.change(&b), a.change(&b)]));
    for wrong in [
        Expected {
            uid: uid(2),
            ..a.change(&b)
        },
        Expected {
            source: &b.inv.source,
            ..a.change(&b)
        },
        Expected {
            field: Field::Forced,
            ..a.change(&b)
        },
        Expected {
            previous: None,
            ..a.change(&b)
        },
        Expected {
            target: None,
            ..a.change(&b)
        },
    ] {
        assert!(check(&[wrong]));
    }
    assert!(
        assess(a.input(), b.input(), &[], || true)
            .vetoes
            .contains(&Veto::Cancelled)
    );
    let unchanged = Fixture::new("old", Layout::Normal);
    assert!(a.check(&unchanged).vetoes.contains(&Veto::Expectation));
    assert!(
        assess(
            a.input(),
            Input {
                packets: None,
                ..b.input()
            },
            &[a.change(&b)],
            || false
        )
        .vetoes
        .contains(&Veto::PacketCoverage)
    );
    b.packets.source.inode += 1;
    assert!(a.check(&b).vetoes.contains(&Veto::PacketCoverage));
    b.inv.source.ctime_ns += 1;
    assert!(a.check(&b).vetoes.contains(&Veto::Source));
}
#[test]
fn container_only_drift_is_not_a_packet_shift() {
    let a = Fixture::new("old", Layout::Normal);
    let mut b = Fixture::new("old", Layout::Drift);
    b.inv.ffprobe.0["format"]["duration"] = json!("0.300000");
    let r = assess(a.input(), b.input(), &[], || false);
    assert_eq!(r.duration_delta_ns, Some(44_000_000));
    assert_eq!(
        a.packets.tracks.values().map(|l| l.count).sum::<usize>(),
        14
    );
    assert_eq!(r.changed_packets.len(), 3);
    assert_eq!(r.changed_packets.values().sum::<usize>(), 0);
    assert!(r.vetoes.contains(&Veto::ContainerDuration));
    assert_eq!(r.metadata.differences.len(), 1);
}
#[test]
fn packet_witnesses() {
    let a = Fixture::new("old", Layout::Normal);
    let mut b = Fixture::new("new", Layout::Normal);
    let l = b.lane();
    l.base = (1, 2000);
    l.end *= 2;
    for row in &mut l.rows {
        for v in [&mut row.pts, &mut row.dts, &mut row.duration] {
            *v = v.map(|n| n * 2);
        }
    }
    assert!(a.check(&b).vetoes.is_empty());
    b.lane().base = (1, 1000);
    assert!(a.check(&b).vetoes.contains(&Veto::Timing));
    b.lane().base = (1, 2000);
    b.lane().rows[1].payload.push(1);
    assert!(a.check(&b).vetoes.contains(&Veto::Payload));
    b.lane().rows[1].dts = Some(i128::MAX);
    assert!(a.check(&b).vetoes.contains(&Veto::Timing));
    b.lane().rows[1].dts = None;
    assert!(a.check(&b).vetoes.contains(&Veto::Timing));
    b.lane().rows.swap(0, 1);
    assert!(a.check(&b).vetoes.contains(&Veto::Order));
    b.lane().rows.pop();
    assert!(a.check(&b).vetoes.contains(&Veto::PacketCoverage));
}
#[test]
fn only_verified_structure_is_tolerated() {
    let a = Fixture::new("old", Layout::Normal);
    for layout in [Layout::Padding, Layout::Relocated] {
        let mut b = Fixture::new("new", layout);
        let r = a.check(&b);
        assert!(r.vetoes.is_empty(), "{:?}", r.vetoes);
        assert!(
            r.structural
                .iter()
                .any(|d| matches!(d, Structural::Padding { .. }))
        );
        if layout == Layout::Relocated {
            assert!(
                r.structural
                    .iter()
                    .any(|d| matches!(d, Structural::Relocated { .. }))
            );
        }
        b.inv.tracks.pop();
        b.inv.streams.pop();
        let r = a.check(&b);
        assert!(r.vetoes.contains(&Veto::Physical));
        assert!(
            r.metadata
                .differences
                .iter()
                .any(|d| d.subject == Subject::Track(uid(3)))
        );
    }
    for (layout, veto) in [
        (Layout::Stale, Veto::StaleIndex),
        (Layout::Internal, Veto::Opaque),
        (Layout::Opaque, Veto::Opaque),
        (Layout::Crc, Veto::Structure),
        (Layout::Duplicate, Veto::Structure),
        (Layout::Unknown, Veto::Structure),
        (Layout::AcrossCluster, Veto::Structure),
    ] {
        let b = Fixture::new("new", layout);
        assert!(a.check(&b).vetoes.contains(&veto));
    }
}

#[test]
fn no_partial_proof_or_unreported_extras() {
    let a = Fixture::new("old", Layout::Normal);
    let mut b = Fixture::new("new", Layout::Normal);
    let wrong = json!("???");
    for change in [
        Expected {
            previous: Some(&wrong),
            ..a.change(&b)
        },
        Expected {
            target: Some(&wrong),
            ..a.change(&b)
        },
    ] {
        assert!(
            assess(a.input(), b.input(), &[change], || false)
                .vetoes
                .contains(&Veto::Expectation)
        );
    }
    b.inv.tracks[0].mkvmerge.0["properties"]["track_name"] = json!("bad");
    assert!(a.check(&b).vetoes.contains(&Veto::Expectation));
    b.inv.tracks[0].mkvmerge.0["properties"]["track_name"] = json!("new");
    b.inv.ffprobe.0.insert("vendor".into(), Value::Null);
    assert!(a.check(&b).vetoes.contains(&Veto::Expectation));
    b.inv.ffprobe.0.remove("vendor");
    b.lane().end += 1;
    assert!(a.check(&b).vetoes.contains(&Veto::PacketCoverage));
    b.lane().end -= 1;
    b.lane().rows[1].pts = Some(33);
    assert!(a.check(&b).vetoes.contains(&Veto::Timing));
    b.lane().rows[1].pts = Some(32);
    b.lane().rows[1].duration = None;
    assert!(a.check(&b).vetoes.contains(&Veto::Timing));
    b.packets.tracks.remove(&uid(2));
    assert!(a.check(&b).vetoes.contains(&Veto::PacketCoverage));
    b.inv.mkvmerge.0.insert("x".repeat(262_145), Value::Null);
    let r = a.check(&b);
    assert!(r.metadata.truncated && r.vetoes.contains(&Veto::Metadata));
}
