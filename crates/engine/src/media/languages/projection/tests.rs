use super::*;
use crate::media::model::{Mapping, Metadata};
use serde_json::json;

fn entry(fields: PhysicalTrack) -> PhysicalEntry {
    PhysicalEntry {
        number: 37,
        track_type: 17,
        fields,
    }
}
fn uid(n: u64) -> TrackUid {
    TrackUid(n.try_into().unwrap())
}
fn observation(p: PhysicalTrack) -> TrackObservation {
    TrackObservation {
        source: SourceIdentity {
            device: 1,
            inode: 2,
            size: 3,
            mtime_ns: 4,
            ctime_ns: 5,
        },
        entries: BTreeMap::from([(uid(u64::MAX), entry(p))]),
    }
}
fn meta(v: Value) -> Metadata {
    Metadata(v.as_object().unwrap().clone())
}
fn inventory(obs: &TrackObservation) -> Inventory {
    Inventory {
        source: obs.source.clone(),
        tracks: vec![Track {
            mkvmerge_id: Some(0),
            uid: Some(uid(u64::MAX)),
            kind: TrackKind::Subtitle,
            mapping: Mapping::Unique {
                global_index: 5,
                type_index: 0,
            },
            mkvmerge: meta(
                json!({"type":"subtitles","properties":{"number":37,"uid":u64::MAX,"language":"eng","forced_track":false}}),
            ),
        }],
        streams: vec![Stream {
            global_index: Some(5),
            kind: TrackKind::Subtitle,
            ffprobe: meta(
                json!({"tags":{"language":"eng"}, "disposition":{"default":1,"forced":0,"comment":0}}),
            ),
        }],
        mkvmerge: Metadata::default(),
        ffprobe: Metadata::default(),
        blockers: vec![],
    }
}

#[test]
fn defaults_are_values_not_declarations_and_absent_is_not_false() {
    let blank = observation(PhysicalTrack::default());
    let inv = inventory(&blank);
    let bound = project(&blank, Some(&inv)).unwrap();
    assert_eq!(bound.inventory_blockers, Some(vec![]));
    let t = &bound.by_uid[&uid(u64::MAX)];
    assert_eq!(
        t.effective,
        EffectiveTrack {
            enabled: true,
            default: true,
            lacing: true,
            forced: Some(false),
            hearing_impaired: None,
            visual_impaired: None,
            text_descriptions: None,
            original: None,
            commentary: None,
            name: None,
            language: EffectiveLanguage::DefaultEnglish
        }
    );
    assert_eq!(t.physical.fields, PhysicalTrack::default());
    assert!(
        t.evidence.language.is_none()
            && t.evidence.region.is_none()
            && t.evidence.flag_roles.is_empty()
    );
    assert_eq!(t.evidence.state, EvidenceState::Uncertain);
    assert_eq!(project(&blank, None).unwrap().by_uid, bound.by_uid);
    let named = entry(PhysicalTrack {
        name: Some(String::new()),
        ..Default::default()
    });
    let empty = project_row(&named, None);
    assert_eq!(empty.effective.name, Some(""));
    assert!(empty.evidence.title_roles.is_empty());
}

#[test]
fn explicit_zero_and_one_stay_distinct_from_unspecified() {
    for bit in [false, true] {
        let e = entry(PhysicalTrack {
            enabled: Some(bit),
            default: Some(bit),
            forced: Some(bit),
            lacing: Some(bit),
            hearing_impaired: Some(bit),
            visual_impaired: Some(bit),
            text_descriptions: Some(bit),
            original: Some(bit),
            commentary: Some(bit),
            ..Default::default()
        });
        let t = project_row(&e, None);
        assert_eq!(
            [t.effective.enabled, t.effective.default, t.effective.lacing],
            [bit; 3]
        );
        assert_eq!(
            [
                t.effective.forced,
                t.effective.hearing_impaired,
                t.effective.visual_impaired,
                t.effective.text_descriptions,
                t.effective.original,
                t.effective.commentary
            ],
            [Some(bit); 6]
        );
        let expected = if bit {
            BTreeSet::from([
                Role::Forced,
                Role::Sdh,
                Role::Descriptive,
                Role::Original,
                Role::Commentary,
            ])
        } else {
            BTreeSet::new()
        };
        assert_eq!(t.evidence.flag_roles, expected);
    }
}

#[test]
fn language_precedence_and_unsupported_preferred_never_fall_back() {
    use EffectiveLanguage::*;
    use LanguageElement::*;
    for (legacy, bcp, selected, base, region, state) in [
        (
            Some("fre"),
            Some("es-MX"),
            Declared(Bcp47, "es-MX"),
            None,
            None,
            EvidenceState::Conflict,
        ),
        (
            Some("spa"),
            Some("es"),
            Declared(Bcp47, "es"),
            Some("es"),
            None,
            EvidenceState::Uncertain,
        ),
        (
            None,
            Some("de-CH"),
            Declared(Bcp47, "de-CH"),
            Some("de"),
            Some("CH"),
            EvidenceState::Consistent,
        ),
        (
            Some("ita"),
            None,
            Declared(Legacy, "ita"),
            Some("it"),
            None,
            EvidenceState::Consistent,
        ),
        (
            Some("fre-ca"),
            None,
            Declared(Legacy, "fre-ca"),
            Some("fr"),
            Some("CA"),
            EvidenceState::Consistent,
        ),
        (
            Some("fre-ca"),
            Some("fr"),
            Declared(Bcp47, "fr"),
            Some("fr"),
            None,
            EvidenceState::Consistent,
        ),
        (
            Some("fre"),
            Some(""),
            Uninterpreted(Bcp47, ""),
            None,
            None,
            EvidenceState::Uncertain,
        ),
        (
            Some("fre"),
            Some("fr-CA-"),
            Uninterpreted(Bcp47, "fr-CA-"),
            None,
            None,
            EvidenceState::Uncertain,
        ),
        (
            Some("fre"),
            Some("zh-x-private"),
            Uninterpreted(Bcp47, "zh-x-private"),
            None,
            None,
            EvidenceState::Uncertain,
        ),
        (
            Some("fre"),
            Some("und"),
            Declared(Bcp47, "und"),
            None,
            None,
            EvidenceState::Uncertain,
        ),
        (
            Some(""),
            None,
            Uninterpreted(Legacy, ""),
            None,
            None,
            EvidenceState::Uncertain,
        ),
        (
            Some("en"),
            None,
            Uninterpreted(Legacy, "en"),
            None,
            None,
            EvidenceState::Uncertain,
        ),
        (
            Some("yue"),
            None,
            Uninterpreted(Legacy, "yue"),
            None,
            None,
            EvidenceState::Uncertain,
        ),
    ] {
        let e = entry(PhysicalTrack {
            language: legacy.map(str::to_owned),
            language_bcp47: bcp.map(str::to_owned),
            ..Default::default()
        });
        let t = project_row(&e, None);
        assert_eq!(
            (
                t.effective.language,
                t.evidence.language.as_deref(),
                t.evidence.region.as_deref(),
                t.evidence.state
            ),
            (selected, base, region, state),
            "{legacy:?} / {bcp:?}"
        );
    }
}

#[test]
fn corroboration_requires_positive_bound_name_and_supported_lossless_pair() {
    let key = uid(u64::MAX);
    for (legacy, bcp, ff, pair) in [
        (
            Some("fre"),
            Some("fr-ca"),
            Some("fra"),
            Some(("fre", "fr-CA")),
        ),
        (Some("ger"), None, Some("de"), Some(("ger", "de"))),
        (None, Some("fr-CA"), Some("fre"), Some(("fre", "fr-CA"))),
        (None, None, Some("eng"), None),
        (Some("fre-ca"), Some("fr"), Some("fre"), None),
        (Some("chi"), Some("zh-Hant-TW"), Some("chi"), None),
        (Some("fre"), Some("fr"), Some("fr-CA"), None),
        (Some("eng"), Some("fr-CA"), Some("fre"), None),
        (Some("fre"), Some("fr-CA"), None, None),
    ] {
        let obs = observation(PhysicalTrack {
            name: Some("FLAC".into()),
            language: legacy.map(str::to_owned),
            language_bcp47: bcp.map(str::to_owned),
            ..Default::default()
        });
        let mut inv = inventory(&obs);
        let props = inv.tracks[0].mkvmerge.0["properties"]
            .as_object_mut()
            .unwrap();
        props.remove("language");
        for (k, v) in [
            ("language", legacy),
            ("language_ietf", bcp),
            ("track_name", Some("FLAC")),
        ] {
            if let Some(v) = v {
                props.insert(k.into(), json!(v));
            }
        }
        let tags = inv.streams[0].ffprobe.0["tags"].as_object_mut().unwrap();
        tags.remove("language");
        if let Some(v) = ff {
            tags.insert("language".into(), json!(v));
        }
        tags.insert("title".into(), json!("FLAC"));
        let view = project(&obs, Some(&inv)).unwrap();
        let c = &view.by_uid[&key].corroboration;
        assert!(c.name);
        assert_eq!(
            c.language_pair.as_ref().map(|(i, b)| (*i, b.as_str())),
            pair,
            "{legacy:?}/{bcp:?}/{ff:?}"
        );
        assert_eq!(
            project(&obs, None).unwrap().by_uid[&key].corroboration,
            Corroboration::default()
        );
        inv.streams[0].ffprobe.0["tags"]
            .as_object_mut()
            .unwrap()
            .remove("title");
        assert!(
            !project(&obs, Some(&inv)).unwrap().by_uid[&key]
                .corroboration
                .name
        );
        if bcp.is_some() {
            inv.tracks[0].mkvmerge.0["properties"]
                .as_object_mut()
                .unwrap()
                .remove("language_ietf");
            assert!(
                project(&obs, Some(&inv)).unwrap().by_uid[&key]
                    .corroboration
                    .language_pair
                    .is_none()
            );
        }
    }
}

#[test]
fn role_bits_are_independent_and_captioning_is_not_hearing_impairment() {
    for (fields, role) in [
        (
            PhysicalTrack {
                hearing_impaired: Some(true),
                ..Default::default()
            },
            Role::Sdh,
        ),
        (
            PhysicalTrack {
                visual_impaired: Some(true),
                text_descriptions: Some(false),
                ..Default::default()
            },
            Role::Descriptive,
        ),
        (
            PhysicalTrack {
                visual_impaired: Some(false),
                text_descriptions: Some(true),
                ..Default::default()
            },
            Role::Descriptive,
        ),
        (
            PhysicalTrack {
                original: Some(true),
                ..Default::default()
            },
            Role::Original,
        ),
        (
            PhysicalTrack {
                commentary: Some(true),
                ..Default::default()
            },
            Role::Commentary,
        ),
    ] {
        let e = entry(fields);
        assert_eq!(
            project_row(&e, None).evidence.flag_roles,
            BTreeSet::from([role])
        );
    }
}

#[test]
fn title_hints_do_not_create_roles_or_regions_and_forced_is_subtitle_only() {
    let mut e = entry(PhysicalTrack {
        name: Some("Español Latino Commentary".into()),
        language: Some("spa".into()),
        forced: Some(true),
        ..Default::default()
    });
    let t = project_row(&e, None);
    assert_eq!(t.evidence.title_roles, BTreeSet::from([Role::Commentary]));
    assert_eq!(t.evidence.title_regions, BTreeSet::from(["419".to_owned()]));
    assert_eq!(t.evidence.region, None);
    assert_eq!(t.evidence.flag_roles, BTreeSet::from([Role::Forced]));
    for kind in [1, 2, 33, 65] {
        e.track_type = kind;
        let t = project_row(&e, None);
        assert_eq!(t.effective.forced, None);
        assert!(t.evidence.flag_roles.is_empty());
        assert_eq!(t.physical.fields.forced, Some(true));
        assert!(t.evidence.reasons.contains("forced_not_applicable"));
    }
    e.fields.commentary = Some(false);
    assert_eq!(
        project_row(&e, None).evidence.state,
        EvidenceState::Conflict
    );
    e.fields.name = Some("not original".into());
    e.fields.original = Some(true);
    assert_eq!(
        project_row(&e, None).evidence.state,
        EvidenceState::Conflict
    );
}

#[test]
fn join_rejects_mismatches_without_partial_rows() {
    let o = observation(PhysicalTrack::default());
    let i = inventory(&o);
    let k = uid(u64::MAX);
    let mut bad = i.clone();
    bad.source.ctime_ns += 1;
    assert_eq!(project(&o, Some(&bad)), Err(BindingError::Source));
    for n in [None, Some(uid(37))] {
        let mut bad = i.clone();
        bad.tracks[0].uid = n;
        assert_eq!(project(&o, Some(&bad)), Err(BindingError::UidSet));
    }
    let mut bad = i.clone();
    bad.tracks.push(bad.tracks[0].clone());
    assert_eq!(project(&o, Some(&bad)), Err(BindingError::UidSet));
    for (field, val, err) in [
        ("uid", json!("18446744073709551614"), BindingError::Uid(k)),
        ("number", json!(0), BindingError::Number(k)),
        ("number", json!("37"), BindingError::Number(k)),
    ] {
        let mut bad = i.clone();
        bad.tracks[0].mkvmerge.0["properties"][field] = val;
        assert_eq!(project(&o, Some(&bad)), Err(err));
    }
    let mut bad = i.clone();
    bad.tracks[0].kind = TrackKind::Audio;
    assert_eq!(project(&o, Some(&bad)), Err(BindingError::Kind(k)));
    let mut bad = i;
    bad.tracks[0]
        .mkvmerge
        .0
        .insert("type".into(), json!("audio"));
    assert_eq!(project(&o, Some(&bad)), Err(BindingError::Kind(k)));
}

#[test]
fn legacy_default_reported_by_tools_is_not_a_competing_declaration() {
    let o = observation(PhysicalTrack {
        language_bcp47: Some("de-CH".into()),
        ..Default::default()
    });
    let i = inventory(&o);
    let k = uid(u64::MAX);
    let projected = project(&o, Some(&i)).unwrap();
    let t = &projected.by_uid[&k];
    assert_eq!(
        (
            t.evidence.language.as_deref(),
            t.evidence.region.as_deref(),
            t.evidence.state
        ),
        (Some("de"), Some("CH"), EvidenceState::Consistent)
    );
    assert_eq!(t.physical.fields.language, None);
}

#[test]
fn reordered_rows_and_missing_number_never_fall_back_to_local_id() {
    let mut o = observation(PhysicalTrack::default());
    let mut i = inventory(&o);
    let k = uid((1 << 53) + 1);
    let mut e = entry(PhysicalTrack {
        name: Some("Comentarios".into()),
        ..Default::default()
    });
    e.number = 83;
    o.entries.insert(k, e);
    let mut row = i.tracks[0].clone();
    row.uid = Some(k);
    row.mkvmerge_id = Some(37);
    row.mapping = Mapping::Missing;
    row.mkvmerge = meta(json!({"type":"subtitles","properties":{"uid":k.0.get().to_string()}}));
    i.tracks.push(row);
    let a = project(&o, Some(&i)).unwrap();
    i.tracks.reverse();
    let b = project(&o, Some(&i)).unwrap();
    assert_eq!(a.by_uid, b.by_uid);
    let t = &a.by_uid[&k];
    assert_eq!(t.physical.number, 83);
    assert!(t.evidence.reasons.contains("unverified_track_number"));
    assert_eq!(t.evidence.title_roles, BTreeSet::from([Role::Commentary]));
}

#[test]
fn bound_language_disagreement_withholds_semantic_value_not_physical_tag() {
    let o = observation(PhysicalTrack {
        language_bcp47: Some("zh-Hant-TW".into()),
        ..Default::default()
    });
    let mut i = inventory(&o);
    let k = uid(u64::MAX);
    i.streams[0].ffprobe =
        meta(json!({"index":5,"codec_type":"subtitle","tags":{"language":"zh-Hans-TW"}}));
    let p = project(&o, Some(&i)).unwrap();
    let t = &p.by_uid[&k];
    assert_eq!(t.evidence.state, EvidenceState::Conflict);
    assert_eq!((&t.evidence.language, &t.evidence.region), (&None, &None));
    assert_eq!(t.effective.language.value(), Some("zh-Hant-TW"));
    i.streams[0].ffprobe.0["index"] = json!(37);
    assert_eq!(project(&o, Some(&i)), Err(BindingError::StreamAddress(k)));
}

#[test]
fn tool_disagreements_are_diagnostics_not_new_declarations() {
    let o = observation(PhysicalTrack {
        commentary: Some(false),
        name: Some("main".into()),
        ..Default::default()
    });
    let mut i = inventory(&o);
    let k = uid(u64::MAX);
    i.tracks[0].mkvmerge.0["properties"]["enabled_track"] = json!(false);
    i.streams[0].ffprobe = meta(
        json!({"tags":{"language":"es-MX","title":"Castellano"},"disposition":{"comment":1,"original":1}}),
    );
    let projected = project(&o, Some(&i)).unwrap();
    let e = &projected.by_uid[&k].evidence;
    assert_eq!(
        (e.language.as_deref(), e.region.as_deref(), e.state),
        (None, None, EvidenceState::Conflict)
    );
    assert!(e.flag_roles.is_empty() && e.title_regions.is_empty());
    for r in [
        "probe_flag_disagreement",
        "probe_language_disagreement",
        "probe_name_disagreement",
        "uncorroborated_probe_flag",
    ] {
        assert!(e.reasons.contains(r), "{r}")
    }
    i.tracks[0].mkvmerge.0["properties"]
        .as_object_mut()
        .unwrap()
        .remove("enabled_track");
    i.tracks[0].mapping = Mapping::Missing;
    let p = project(&o, Some(&i)).unwrap();
    let e = &p.by_uid[&k].evidence;
    assert_eq!(e.state, EvidenceState::Uncertain);
    assert!(e.reasons.contains("unproven_mapping"));
    assert!(!e.reasons.contains("probe_language_disagreement"));
    assert!(!p.inventory_blockers.unwrap().is_empty());
}
