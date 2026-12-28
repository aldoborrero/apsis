#![cfg(unix)]
use std::fs::{DirBuilder, File, OpenOptions};
use std::os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use apsis_engine::media::model::{SourceIdentity, TrackUid};
use apsis_engine::media::reader::{
    EffectiveLanguage, NotProven, NotProven::UnsupportedLayout, PhysicalTrack, TrackObservation,
    read_observation,
};
use std::collections::BTreeMap;
use std::io::{Seek, SeekFrom};
type Result<T> = std::result::Result<T, NotProven>;

fn id_bytes(id: u32) -> Vec<u8> {
    id.to_be_bytes()
        .into_iter()
        .skip_while(|&n| n == 0)
        .collect()
}

fn elem(id: u32, payload: &[u8]) -> Vec<u8> {
    let mut result = id_bytes(id);
    // Fixed four-byte finite size to keep fixture offsets deterministic.
    assert!(payload.len() < 0x0fff_ffff);
    result.extend_from_slice(&(u32::try_from(payload.len()).unwrap() | 0x1000_0000).to_be_bytes());
    result.extend_from_slice(payload);
    result
}

// Use real positional I/O in every parser test; no second in-memory parser.
struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "apsis-ranges-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }
    fn file(&self, name: &str, data: &[u8]) -> File {
        let file = OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .mode(0o600)
            .open(self.0.join(name))
            .unwrap();
        file.write_all_at(data, 0).unwrap();
        file
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

fn identity(file: &File) -> SourceIdentity {
    let m = file.metadata().unwrap();
    let ns = |s: i64, n: i64| i128::from(s) * 1_000_000_000 + i128::from(n);
    SourceIdentity {
        device: m.dev(),
        inode: m.ino(),
        size: m.len(),
        mtime_ns: ns(m.mtime(), m.mtime_nsec()),
        ctime_ns: ns(m.ctime(), m.ctime_nsec()),
    }
}
const HEADER: u32 = 0x1a45_dfa3;
const SEGMENT: u32 = 0x1853_8067;
const INFO: u32 = 0x1549_a966;
const CLUSTER: u32 = 0x1f43_b675;
const TRACKS: u32 = 0x1654_ae6b;
const SEEK_HEAD: u32 = 0x114d_9b74;
const ENTRY: u32 = 0xae;
const VOID: u32 = 0xec;
const UID: u32 = 0x73c5;
const NAME: u32 = 0x536e;
const ISO: u32 = 0x0022_b59c;
const IETF: u32 = 0x0022_b59d;
const TRACK_NUMBER: u32 = 0xd7;
const MAX_TEXT: usize = 4096;
const MAX_CHILDREN: usize = 256;
fn document_with(body: &[u8]) -> Vec<u8> {
    [
        elem(HEADER, &elem(0x4282, b"matroska")),
        elem(SEGMENT, body),
    ]
    .concat()
}

fn doc(entries: &[u8]) -> Vec<u8> {
    document_with(
        &[
            elem(INFO, &[]),
            elem(CLUSTER, &[0xff]),
            elem(TRACKS, entries),
        ]
        .concat(),
    )
}

fn entry(uid: u64, number: u16, extra: &[u8]) -> Vec<u8> {
    elem(
        ENTRY,
        &[
            elem(UID, &uid.to_be_bytes()),
            elem(TRACK_NUMBER, &number.to_be_bytes()),
            elem(0x83, &[17]),
            extra.to_vec(),
        ]
        .concat(),
    )
}

fn observe(bytes: &[u8]) -> Result<TrackObservation> {
    let scratch = Scratch::new();
    let file = scratch.file("doc", bytes);
    read_observation(&file, &identity(&file), || false)
}

fn read(bytes: &[u8]) -> Result<BTreeMap<TrackUid, PhysicalTrack>> {
    Ok(observe(bytes)?
        .entries()
        .iter()
        .map(|(uid, e)| (*uid, e.fields.clone()))
        .collect())
}

const FLAGS: [u32; 9] = [
    0xb9, 0x88, 0x55aa, 0x9c, 0x55ab, 0x55ac, 0x55ad, 0x55ae, 0x55af,
];

#[test]
fn physical_values_bind_to_exact_uid_and_individual_flag() {
    let mut entries = entry(u64::MAX, 1, &elem(NAME, &[]));
    for (i, flag_id) in FLAGS.iter().enumerate() {
        let fields = [
            elem(*flag_id, &[0]),
            elem(FLAGS[(i + 1) % 9], &[0, 1]),
            elem(ISO, b"fre"),
            elem(IETF, b"es-MX"),
            elem(NAME, "Pista ñ\0\0".as_bytes()),
        ]
        .concat();
        entries.extend(entry(
            (1 << 53) + 1 + i as u64,
            2 + u16::try_from(i).unwrap(),
            &fields,
        ));
    }
    let mut tracks = read(&doc(&entries)).unwrap();
    assert_eq!(
        tracks.remove(&TrackUid(u64::MAX.try_into().unwrap())),
        Some(PhysicalTrack {
            name: Some(String::new()),
            ..Default::default()
        })
    );
    for (i, (uid, t)) in tracks.into_iter().enumerate() {
        assert_eq!(uid.0.get(), (1 << 53) + 1 + i as u64);
        let actual = [
            t.enabled,
            t.default,
            t.forced,
            t.lacing,
            t.hearing_impaired,
            t.visual_impaired,
            t.text_descriptions,
            t.original,
            t.commentary,
        ];
        let mut expected = [None; 9];
        expected[i] = Some(false);
        expected[(i + 1) % 9] = Some(true);
        assert_eq!(actual, expected);
        assert_eq!(
            (
                t.language.as_deref(),
                t.language_bcp47.as_deref(),
                t.name.as_deref()
            ),
            (Some("fre"), Some("es-MX"), Some("Pista ñ"))
        );
    }
}

#[test]
fn defaults_never_invent_physical_declarations() {
    use EffectiveLanguage::{Bcp47, DefaultEnglish, Legacy, Uninterpreted};
    for (legacy, modern, expected) in [
        (None, None, DefaultEnglish),
        (Some(""), None, DefaultEnglish),
        (Some("\0"), None, Uninterpreted("")),
        (Some("eng"), None, Legacy("eng")),
        (Some("eng"), Some("es-ES"), Bcp47("es-ES")),
        (Some("eng"), Some("bad--tag"), Uninterpreted("bad--tag")),
        (Some("eng"), Some(""), Uninterpreted("")),
    ] {
        let mut fields = legacy.map_or_else(Vec::new, |v| elem(ISO, v.as_bytes()));
        if let Some(tag) = modern {
            fields.extend(elem(IETF, tag.as_bytes()));
        }
        let tracks = read(&doc(&entry(1, 1, &fields))).unwrap();
        let track = tracks.values().next().unwrap();
        assert_eq!(track.effective_language(), expected);
        assert_eq!(track.language_empty_element, legacy == Some(""));
        assert_eq!(
            track.language.as_deref(),
            legacy.map(|v| v.trim_end_matches('\0'))
        );
        assert_eq!(track.language_bcp47.as_deref(), modern);
    }
}

#[test]
fn zero_length_flags_explicitly_reject_the_observation() {
    for id in FLAGS {
        assert_eq!(
            read(&doc(&entry(1, 1, &elem(id, &[])))),
            Err(UnsupportedLayout)
        );
    }
}

#[test]
fn ambiguous_fields_identities_or_invalid_values_give_no_rows() {
    let good = entry(1, 1, &[]);
    let invalid = |second: Vec<u8>| {
        assert_eq!(
            read(&doc(&[good.clone(), second].concat())),
            Err(UnsupportedLayout)
        );
    };
    invalid(entry(1, 2, &[]));
    invalid(entry(2, 1, &[]));
    invalid(entry(0, 2, &[]));
    invalid(entry(2, 0, &[]));
    for id in FLAGS
        .into_iter()
        .chain([UID, TRACK_NUMBER, 0x83, ISO, IETF, NAME])
    {
        invalid(entry(2, 2, &elem(id, &[1]).repeat(2)));
    }
    for child in [
        elem(NAME, &[0xff]),
        elem(NAME, b"a\0b"),
        elem(ISO, &[0x80]),
        elem(IETF, &[0x17]),
        elem(0x88, &[2]),
        elem(0x88, &[]),
        elem(0x88, &[0; 9]),
        elem(0xf1, &[]),
        vec![0xb9, 0x82, 1],
        vec![0xb9, 0xff],
    ] {
        invalid(entry(2, 2, &child));
    }
    for value in [None, Some(vec![]), Some(vec![0]), Some(vec![0; 9])] {
        let mut fields = [elem(UID, &[2]), elem(TRACK_NUMBER, &[2])].concat();
        if let Some(v) = value {
            fields.extend(elem(0x83, &v));
        }
        invalid(elem(ENTRY, &fields));
    }
    for field in [UID, TRACK_NUMBER] {
        invalid(elem(ENTRY, &elem(field, &[2])));
    }
}

#[test]
fn fail_closed_for_layout_truncation_and_limits() {
    let t = elem(TRACKS, &entry(1, 1, &[]));
    let body = [elem(INFO, &[]), elem(CLUSTER, &[]), t.clone()].concat();
    let finite = document_with(&body);
    for end in 0..finite.len() {
        assert!(read(&finite[..end]).is_err());
    }
    for extra in [t, elem(0xf1, &[]), [id_bytes(CLUSTER), vec![0xff]].concat()] {
        assert_eq!(
            read(&document_with(&[body.clone(), extra].concat())),
            Err(UnsupportedLayout)
        );
    }
    assert_eq!(
        read(
            &[
                elem(HEADER, &elem(0x4282, b"matroska")),
                id_bytes(SEGMENT),
                vec![0xff],
                body
            ]
            .concat()
        ),
        Err(UnsupportedLayout)
    );
    assert_eq!(
        read(&doc(&entry(1, 1, &elem(NAME, &vec![0; MAX_TEXT + 1])))),
        Err(NotProven::Limit)
    );
    assert_eq!(
        read(&doc(&entry(
            1,
            1,
            &elem(VOID, &[]).repeat(MAX_CHILDREN - 2)
        ))),
        Err(NotProven::Limit)
    );
    let entries: Vec<_> = (1..=257_u16)
        .flat_map(|i| entry(i.into(), i, &[]))
        .collect();
    assert_eq!(read(&doc(&entries)), Err(NotProven::Limit));
}

#[test]
fn only_direct_track_fields_are_observed() {
    // The SeekHead isn't an authority about where Tracks lives. Nor can
    // bytes in a Cluster, Video or CodecPrivate create physical track flags.
    let nested = elem(0x88, &[1]);
    let e = entry(4, 1, &[elem(0xe0, &nested), elem(0x63a2, &nested)].concat());
    let b = [
        elem(INFO, &[]),
        elem(SEEK_HEAD, &nested),
        elem(CLUSTER, &e),
        elem(TRACKS, &e),
    ]
    .concat();
    let observed = read(&document_with(&b)).unwrap();
    assert_eq!(
        observed[&TrackUid(4.try_into().unwrap())],
        PhysicalTrack::default()
    );
    for header in [
        elem(0x4282, b"webm"),
        elem(0x4282, b"matroska").repeat(2),
        [elem(0x4282, b"matroska"), elem(0x42f7, &[2])].concat(),
    ] {
        assert_eq!(
            read(&[elem(HEADER, &header), elem(SEGMENT, &b)].concat()),
            Err(UnsupportedLayout)
        );
    }
}

#[test]
fn segment_is_streamed_past_the_old_limit() {
    let t = elem(TRACKS, &entry(1, 1, &[]));
    let info = elem(INFO, &[]);
    let body = [info.clone(), t.clone(), elem(CLUSTER, &[]).repeat(4095)].concat();
    assert_eq!(observe(&document_with(&body)).unwrap().order().len(), 1);
    for suffix in [t, info, vec![0xec, 0x81]] {
        assert_eq!(
            observe(&document_with(&[body.clone(), suffix].concat())),
            Err(UnsupportedLayout)
        );
    }
}

#[test]
fn interrupted_walk_never_returns_partial_tracks() {
    use std::cell::Cell;
    let scratch = Scratch::new();
    let bytes = doc(&entry(1, 1, &elem(NAME, b"A")));
    let file = scratch.file("doc", &bytes);
    let src = identity(&file);
    let checks = Cell::new(0);
    read_observation(&file, &src, || {
        checks.set(checks.get() + 1);
        false
    })
    .unwrap();
    for stop in [1, checks.get() / 2, checks.get()] {
        let count = Cell::new(0);
        assert_eq!(
            read_observation(&file, &src, || {
                count.set(count.get() + 1);
                count.get() == stop
            }),
            Err(NotProven::Cancelled)
        );
    }
    let changed = Cell::new(false);
    // Change the descriptor after the initial stat but keep all observed bytes.
    let count = Cell::new(0);
    let result = read_observation(&file, &src, || {
        count.set(count.get() + 1);
        if count.get() == 3 {
            file.set_len(src.size + 1).unwrap();
            changed.set(true);
        }
        false
    });
    assert!(changed.get());
    assert_eq!(result, Err(NotProven::SourceMismatch));
    let truncated = identity(&file);
    count.set(0);
    assert_eq!(
        read_observation(&file, &truncated, || {
            count.set(count.get() + 1);
            if count.get() == 3 {
                file.set_len(0).unwrap();
            }
            false
        }),
        Err(NotProven::NoContentEvidence)
    );
}

#[test]
fn nested_count_is_shared_across_entries() {
    // Two roots, DocType, and four mandatory envelopes per track.
    for n in [32_767, 32_768, 32_769] {
        let mut voids = n - 3 - 4 * 130;
        let mut entries = Vec::new();
        for id in 1..=130_u16 {
            let count = voids.min(253);
            entries.extend(entry(id.into(), id, &elem(VOID, &[]).repeat(count)));
            voids -= count;
        }
        assert_eq!(voids, 0);
        let result = observe(&doc(&entries));
        if n > 32_768 {
            assert_eq!(result, Err(NotProven::NestedLimit));
        } else {
            assert_eq!(result.unwrap().stats().nested_elements, n);
        }
    }
}

#[test]
fn retained_text_and_read_bytes_are_distinct_budgets() {
    let sample = |len: usize, padding: bool| {
        let mut left = len;
        let mut entries = Vec::new();
        for id in 1..=256_u16 {
            let mut fields = Vec::new();
            for field in [NAME, ISO, IETF] {
                let size = left.min(MAX_TEXT);
                fields.extend(elem(field, &vec![if padding { 0 } else { b'a' }; size]));
                left -= size;
            }
            entries.extend(entry(id.into(), id, &fields));
        }
        assert_eq!(left, 0);
        observe(&doc(&entries))
    };
    let mib = 1 << 20;
    for retained in [mib - 1, mib] {
        assert_eq!(
            sample(retained, false).unwrap().stats().text_bytes,
            retained
        );
    }
    assert_eq!(sample(mib + 1, false), Err(NotProven::TextLimit));
    let overhead = sample(0, true).unwrap().stats().bytes;
    for bytes in [2 * mib - 1, 2 * mib] {
        let stats = sample(bytes - overhead, true).unwrap().stats();
        assert_eq!((stats.bytes, stats.text_bytes), (bytes, 0));
    }
    assert_eq!(
        sample(2 * mib + 1 - overhead, true),
        Err(NotProven::ReadLimit)
    );
}

#[test]
fn binding_requires_the_same_source_and_all_unique_addresses() {
    use apsis_engine::media::model::{Inventory, Mapping, Metadata, Track, TrackKind};
    let obs = observe(&doc(&[entry(2, 1, &[]), entry(1, 2, &[])].concat())).unwrap();
    let make = |uid: u64, number: u64| Track {
        uid: Some(TrackUid(uid.try_into().unwrap())),
        mkvmerge_id: None,
        kind: TrackKind::Subtitle,
        mapping: Mapping::Missing,
        mkvmerge: Metadata(
            serde_json::from_value(
                serde_json::json!({"type":"subtitles","properties":{"uid":uid,"number":number}}),
            )
            .unwrap(),
        ),
    };
    let mut inv = Inventory {
        source: obs.source().clone(),
        tracks: vec![make(1, 2), make(2, 1)],
        streams: vec![],
        mkvmerge: Metadata::default(),
        ffprobe: Metadata::default(),
        blockers: vec![],
    };
    assert_eq!(obs.order()[0].0.get(), 2);
    assert!(obs.matches_inventory(&inv));
    inv.source.inode ^= 1;
    assert!(!obs.matches_inventory(&inv));
    inv.source = obs.source().clone();
    for wrong in [make(2, 1), make(1, 1), make(3, 2)] {
        inv.tracks[0] = wrong;
        assert!(!obs.matches_inventory(&inv));
    }
    inv.tracks.pop();
    assert!(!obs.matches_inventory(&inv));
}

#[test]
fn fd_identity_and_cursor_are_preserved() {
    let scratch = Scratch::new();
    let mut f = scratch.file("a", &doc(&entry(1, 1, &[])));
    let src = identity(&f);
    f.seek(SeekFrom::Start(7)).unwrap();
    assert_eq!(
        read_observation(&f, &src, || false)
            .unwrap()
            .entries()
            .len(),
        1
    );
    assert_eq!(f.stream_position().unwrap(), 7);
    let wrong = SourceIdentity {
        inode: src.inode ^ 1,
        ..src.clone()
    };
    assert_eq!(
        read_observation(&f, &wrong, || false),
        Err(NotProven::SourceMismatch)
    );
    f.set_len(src.size - 1).unwrap();
    assert_eq!(
        read_observation(&f, &src, || false),
        Err(NotProven::SourceMismatch)
    );
}
