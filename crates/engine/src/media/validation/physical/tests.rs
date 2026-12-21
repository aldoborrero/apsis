mod normalization;

use std::io::{Seek, SeekFrom};

use super::super::ebml::{HEADER, SEGMENT};
use super::super::test_support::*;
use super::*;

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

fn read(bytes: &[u8]) -> Result<BTreeMap<TrackUid, PhysicalTrack>> {
    let scratch = Scratch::new();
    let f = scratch.file("doc", bytes);
    read_tracks(&f, &identity(&f))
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
fn language_default_depends_on_payload_size_not_trimmed_text() {
    use crate::media::languages::projection::{EffectiveLanguage::*, LanguageElement::*, project};

    for (legacy, bcp, selected, semantic) in [
        (None, None, DefaultEnglish, None),
        (Some(&b""[..]), None, DefaultEnglish, None),
        (Some(&b"\0\0"[..]), None, Uninterpreted(Legacy, ""), None),
        (
            Some(&b"eng\0"[..]),
            None,
            Declared(Legacy, "eng"),
            Some("en"),
        ),
        (
            Some(&b""[..]),
            Some("de-CH"),
            Declared(Bcp47, "de-CH"),
            Some("de"),
        ),
        (Some(&b""[..]), Some(""), Uninterpreted(Bcp47, ""), None),
    ] {
        let mut children = legacy.map_or_else(Vec::new, |raw| elem(ISO, raw));
        if let Some(tag) = bcp {
            children.extend(elem(IETF, tag.as_bytes()));
        }
        let scratch = Scratch::new();
        let file = scratch.file("doc", &doc(&entry(1, 1, &children)));
        let observation = read_observation(&file, &identity(&file)).unwrap();
        let view = project(&observation, None).unwrap();
        let track = &view.by_uid[&TrackUid(1.try_into().unwrap())];
        let fields = &track.physical.fields;
        assert_eq!(fields.language_empty_element, legacy == Some(&[][..]));
        assert_eq!(
            fields.language.as_deref(),
            legacy.map(|raw| std::str::from_utf8(raw).unwrap().trim_end_matches('\0'))
        );
        assert_eq!(track.effective.language, selected);
        assert_eq!(track.evidence.language.as_deref(), semantic);
        assert_eq!(track.corroboration.language_pair, None);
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
fn fd_identity_and_cursor_are_preserved() {
    let scratch = Scratch::new();
    let mut f = scratch.file("a", &doc(&entry(1, 1, &[])));
    let src = identity(&f);
    f.seek(SeekFrom::Start(7)).unwrap();
    assert_eq!(read_tracks(&f, &src).unwrap().len(), 1);
    assert_eq!(f.stream_position().unwrap(), 7);
    let wrong = SourceIdentity {
        inode: src.inode ^ 1,
        ..src.clone()
    };
    assert_eq!(read_tracks(&f, &wrong), Err(NotProven::SourceMismatch));
    f.set_len(src.size - 1).unwrap();
    assert_eq!(read_tracks(&f, &src), Err(NotProven::SourceMismatch));
}
