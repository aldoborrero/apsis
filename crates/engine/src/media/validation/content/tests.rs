//! Tiny synthetic EBML envelopes. Opaque bytes need not be decodable: the
//! verifier must not be able to discard their differences on that account.

use std::fs::{DirBuilder, OpenOptions};
use std::io::{Seek, SeekFrom};
use std::os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::super::{SizeLimit, validate, validate_copy};
use super::*;
use crate::media::{
    execution::MetadataEdit,
    inventory,
    model::{Capture, Manifest, Mapping, Metadata, SourceIdentity, TrackKind},
    preservation,
};

fn id_bytes(id: u32) -> Vec<u8> {
    id.to_be_bytes()
        .into_iter()
        .skip_while(|&n| n == 0)
        .collect()
}

fn elem(id: u32, payload: &[u8]) -> Vec<u8> {
    let mut result = id_bytes(id);
    // Fixed two-byte finite size to keep fixture offsets deterministic.
    result.extend_from_slice(&(u16::try_from(payload.len()).unwrap() | 0x4000).to_be_bytes());
    result.extend_from_slice(payload);
    result
}

fn body(name: &[u8], extra: &[u8]) -> Vec<u8> {
    let seek = |pos: u16| {
        elem(
            SEEK_HEAD,
            &elem(
                0x4dbb,
                &[
                    elem(0x53ab, &id_bytes(TRACKS)),
                    elem(0x53ac, &pos.to_be_bytes()),
                ]
                .concat(),
            ),
        )
    };
    let tracks = elem(
        TRACKS,
        &elem(
            0xae,
            &[
                elem(UID, &[42]),
                elem(NAME, name),
                elem(0x63a2, b"opaque_codec_private"),
                elem(0x41e4, b"dovi_config"),
                elem(IETF, b"es-MX"),
                extra.to_vec(),
            ]
            .concat(),
        ),
    );
    [
        seek(u16::try_from(seek(0).len()).unwrap()),
        tracks,
        elem(VOID, b"padding"),
        elem(INFO, b"timestamp_scale"),
        elem(CLUSTER, b"block_time_pts_payload_dovi_rpu"),
        elem(0x1941_a469, b"attachment_bytes"),
        elem(0x1043_a770, b"chapter_targets"),
        elem(0x1254_c367, b"tag_tree"),
        elem(0x1c53_bb6b, b"cue_time_position"),
    ]
    .concat()
}

fn segment(name: &[u8], extra: &[u8]) -> Vec<u8> {
    [
        elem(HEADER, &elem(0x4282, b"matroska")),
        elem(SEGMENT, &body(name, extra)),
    ]
    .concat()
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

fn prove(a: &[u8], b: &[u8]) -> Result<()> {
    let scratch = Scratch::new();
    let left = scratch.file("a", a);
    let right = scratch.file("b", b);
    let uid = TrackUid(42.try_into().unwrap());
    let t = Track {
        uid: Some(uid),
        mkvmerge_id: Some(0),
        kind: TrackKind::Subtitle,
        mapping: Mapping::Unique {
            global_index: 0,
            type_index: 0,
        },
        mkvmerge: Metadata(serde_json::Map::from_iter([(
            "properties".into(),
            serde_json::json!({"track_name":"old"}),
        )])),
    };
    let e = MetadataEdit {
        uid,
        name: Some("new".into()),
        language: None,
        language_ietf: None,
    };
    compare(
        (&left, a.len()),
        (&right, b.len()),
        &BTreeMap::from([(uid, &e)]),
        &[t],
    )
}

#[test]
fn exact_authorized_bytes_only_even_when_names_and_sizes_match() {
    let a = segment(b"old", &[]);
    let b = segment(b"new", &[]);
    assert_eq!(prove(&a, &b), Ok(()));
    assert_eq!(prove(&segment(b"hid", &[]), &b), Err(ContentDifference));
    for key in [
        "new",
        "dovi_config",
        "opaque_codec_private",
        "es-MX",
        "timestamp_scale",
        "pts_payload",
        "dovi_rpu",
        "attachment_bytes",
        "chapter_targets",
        "tag_tree",
        "cue_time_position",
    ] {
        let mut bad = b.clone();
        let pos = bad
            .windows(key.len())
            .position(|w| w == key.as_bytes())
            .unwrap();
        bad[pos] ^= 1;
        assert_eq!(prove(&a, &bad), Err(ContentDifference), "{key}");
    }
}

#[test]
fn padding_offsets_and_order() {
    let (a, mut b) = (segment(b"old", &[]), segment(b"new", &[]));
    let void = elem(VOID, b"padding");
    let start = b.windows(void.len()).position(|w| w == void).unwrap();
    b[start + void.len() - 1] ^= 1;
    assert_eq!(prove(&a, &b), Ok(())); // only Segment-level padding
    let info_len = elem(INFO, b"timestamp_scale").len();
    b[start..start + void.len() + info_len].rotate_left(void.len());
    assert_eq!(prove(&a, &b), Err(ContentDifference)); // same Info, different offset
    let (x, y) = (elem(VOID, b"one"), elem(0x86, b"two"));
    let a = segment(b"old", &[&x[..], &y[..]].concat());
    let b = segment(b"new", &[&y[..], &x[..]].concat());
    assert_eq!(prove(&a, &b), Err(ContentDifference)); // reordered TrackEntry children
    let b = segment(b"new", &[&elem(VOID, b"two")[..], &y[..]].concat());
    assert_eq!(prove(&a, &b), Err(ContentDifference)); // nested padding still protected
}

#[test]
fn short_positional_read_cannot_prove_equality() {
    let scratch = Scratch::new();
    let a = scratch.file("a", b"");
    let b = scratch.file("b", b"");
    let len = range::CHUNK + 1;
    a.set_len(len as u64).unwrap();
    b.set_len((len - 1) as u64).unwrap();
    let mut io = Buffers::default();
    assert_eq!(
        io.equal(View::root((&a, len)), View::root((&b, len))),
        Err(NotProven::NoContentEvidence)
    );
}

#[test]
fn malformed_ambiguous_or_unhandled_evidence_fails_closed() {
    for extra in [
        elem(NAME, b"also named"),
        elem(UID, &[42]),
        elem(CRC, &[0; 4]),
    ] {
        assert_eq!(
            prove(&segment(b"old", &extra), &segment(b"new", &extra)),
            Err(UnsupportedLayout)
        );
    }
    let a = segment(b"old", &[]);
    let b = segment(b"new", &[]);
    for n in 0..b.len() {
        assert!(prove(&a, &b[..n]).is_err());
    }
    let mut wrong_seek = b;
    // The target ID is correct, but the seek points into the Track header.
    let offset = wrong_seek
        .windows(2)
        .position(|w| w == [0x53, 0xac])
        .unwrap()
        + 5;
    wrong_seek[offset] ^= 1;
    assert_eq!(prove(&a, &wrong_seek), Err(UnsupportedLayout));
    let parse = |bytes: &[u8]| {
        let dir = Scratch::new();
        let file = dir.file("raw", bytes);
        elements(View::root((&file, bytes.len()))).map(|elems| elems.len())
    };
    // A four-byte ID and an eight-byte size straddle a chunk boundary;
    // then corrupt the last byte of the size so it exceeds its parent.
    let mut crossing = elem(VOID, &vec![0; range::CHUNK - 5]);
    assert_eq!(crossing.len(), range::CHUNK - 2);
    crossing.extend_from_slice(&id_bytes(CLUSTER));
    crossing.extend_from_slice(&[1, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(parse(&crossing), Ok(2));
    *crossing.last_mut().unwrap() = 1;
    assert_eq!(parse(&crossing), Err(UnsupportedLayout));
    assert_eq!(parse(&[0xec, 0xff]), Err(UnsupportedLayout));
    assert_eq!(parse(&[0xec, 0x80].repeat(4096)), Ok(4096));
    assert_eq!(parse(&[0xec, 0x80].repeat(4097)), Err(NotProven::Limit));
    // Largest finite eight-byte size: cannot escape this parent or wrap.
    assert_eq!(
        parse(&[0xec, 1, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xfe]),
        Err(UnsupportedLayout)
    );
}

// Synthetic observations, not probe output. Exercise the complete validator
// here; the separate opt-in CLI/engine tests still cover actual captures.
fn manifest(file: &File, title: &str) -> Manifest {
    use serde_json::json;
    let m = file.metadata().unwrap();
    let ns = |s: i64, n: i64| i128::from(s) * 1_000_000_000 + i128::from(n);
    let src = SourceIdentity {
        device: m.dev(),
        inode: m.ino(),
        size: m.len(),
        mtime_ns: ns(m.mtime(), m.mtime_nsec()),
        ctime_ns: ns(m.ctime(), m.ctime_nsec()),
    };
    let mk = json!({
        "container": {"type":"Matroska", "supported":true, "recognized":true},
        "errors":[], "warnings":[], "attachments":[], "chapters":[], "global_tags":[], "track_tags":[],
        "tracks":[{"id":0, "type":"audio", "properties":{
            "uid":42, "codec_id":"A_OPUS", "language":"spa", "language_ietf":"es-MX",
            "track_name":title, "forced_track":false
        }}]
    }).to_string();
    let ff = json!({
        "format":{"format_name":"matroska,webm"}, "chapters":[],
        "streams":[{"index":0, "codec_type":"audio", "codec_name":"opus",
            "tags":{"title":title, "language":"spa"}, "disposition":{"forced":0}
        }]
    })
    .to_string();
    preservation::manifest(
        inventory::build_inventory(
            Capture {
                json: &mk,
                source: &src,
            },
            Capture {
                json: &ff,
                source: &src,
            },
        )
        .unwrap(),
    )
}

// Use sparse zero-filled cluster data so neither setup nor the proof needs
// an input-sized allocation. Return the raw Cluster start (comparison origin).
fn sparse_copy(dir: &Scratch, name: &str, title: &[u8], total: u32) -> (File, u64) {
    let mut prefix = elem(HEADER, &elem(0x4282, b"matroska"));
    for (id, body) in [(SEGMENT, body(title, &[])), (CLUSTER, vec![])] {
        prefix.extend_from_slice(&id_bytes(id));
        let len = total - u32::try_from(prefix.len()).unwrap() - 4;
        assert!(len < 0x0fff_ffff);
        prefix.extend_from_slice(&(0x1000_0000 | len).to_be_bytes());
        prefix.extend_from_slice(&body);
    }
    let file = dir.file(name, &prefix);
    file.set_len(u64::from(total)).unwrap();
    (file, u64::try_from(prefix.len() - 8).unwrap())
}

#[test]
fn large_sparse_copy() {
    const TOTAL: u32 = 64 << 20;
    let scratch = Scratch::new();
    drop(sparse_copy(&scratch, "before", b"old", TOTAL));
    let (writer, raw) = sparse_copy(&scratch, "after", b"new", TOTAL);
    let mut a = File::open(scratch.0.join("before")).unwrap();
    let mut b = File::open(scratch.0.join("after")).unwrap();
    a.seek(SeekFrom::Start(17)).unwrap();
    b.seek(SeekFrom::Start(23)).unwrap();
    let before = manifest(&a, "old");
    let after = manifest(&b, "new");
    let edit = MetadataEdit {
        uid: TrackUid(42.try_into().unwrap()),
        name: Some("new".into()),
        language: None,
        language_ietf: None,
    };
    let project = |m: &Manifest| {
        Some(if m.inventory.source == before.inventory.source {
            vec![edit.clone()]
        } else {
            vec![]
        })
    };
    let files = Some((&a, &b));
    let edits = std::slice::from_ref(&edit);
    let proof = |m: &Manifest| validate(&before, m, edits, files, project, SizeLimit::Synthetic);
    assert_eq!(
        validate_copy(&before, &after, edits, files, project),
        Err(NotProven::Limit)
    );
    assert_eq!(
        SizeLimit::Synthetic.length(u64::from(TOTAL) + 1),
        Err(NotProven::Limit)
    );
    assert_eq!(SizeLimit::Synthetic.length(0), Err(NotProven::Limit));
    assert_eq!(SizeLimit::Trial.length(16 << 20), Ok(16 << 20));
    assert_eq!(
        SizeLimit::Trial.length((16 << 20) + 1),
        Err(NotProven::Limit)
    );
    assert_eq!(proof(&after), Ok(()));
    let chunk = range::CHUNK as u64;
    for pos in [
        raw + chunk - 1,
        raw + chunk,
        raw + chunk + 1,
        16 << 20,
        u64::from(TOTAL) - 1,
    ] {
        writer.write_all_at(&[1], pos).unwrap();
        assert_eq!(
            proof(&manifest(&b, "new")),
            Err(ContentDifference),
            "mutation at {pos}"
        );
        writer.write_all_at(&[0], pos).unwrap();
    }
    writer.set_len(u64::from(TOTAL) - 1).unwrap();
    assert_eq!(proof(&after), Err(NotProven::SourceMismatch));
    assert_eq!(proof(&manifest(&b, "new")), Err(UnsupportedLayout));
    assert_eq!(a.stream_position().unwrap(), 17);
    assert_eq!(b.stream_position().unwrap(), 23);
}
