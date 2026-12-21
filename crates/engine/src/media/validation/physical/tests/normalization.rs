//! Synthetic `TrackEntry` bytes and two independently constructed metadata captures.
mod regressions;

use super::*;
use crate::{
    media::{
        execution::{
            AudioMetadataDelta, AudioMetadataTarget, DisposableCopyTrial, LanguagePair,
            MetadataEdit,
        },
        inventory::build_inventory,
        model::{Capture, LibraryKind},
    },
    plan::policy::{Operation, PolicyPlan, Status},
    policy::{CompiledPolicy, LibraryId, compile_policy},
};
use serde_json::{Value, json};

const CONFIG: &str = "policy_version=1\n[libraries]\nunit='local'\nchild='child'\noff='off'\n[profiles.local]\nnormalize_audio_metadata=true\naudio_title='audio'\n[profiles.child]\nextends='local'\n[profiles.off]\nextends='local'\nnormalize_audio_metadata=false\n[naming.languages]\nja='Japanese'\nen='English'\n[templates.audio]\nscope='audio'\ntext='{language}'";
const TRACK: u64 = (1 << 60) + 1;
fn uid() -> TrackUid {
    TrackUid(TRACK.try_into().unwrap())
}
fn lib(s: &str) -> LibraryId {
    s.to_owned().try_into().unwrap()
}
fn target(iso: &str, tag: &str, title: &str) -> AudioMetadataTarget {
    AudioMetadataTarget {
        uid: uid(),
        name: title.into(),
        language: LanguagePair {
            bibliographic: iso.into(),
            bcp47: tag.into(),
        },
    }
}
struct Fixture {
    fields: Vec<(u32, Vec<u8>)>,
    other_entries: Vec<u8>,
    kind: u8,
    mk: Value,
    ff: Value,
}
impl Fixture {
    fn new(iso: &str, name: Option<&str>) -> Self {
        let mut fields = vec![(ISO, iso.as_bytes().to_vec())];
        fields.extend([0x55ab, 0x55ac, 0x55ad, 0x55af].map(|id| (id, vec![0])));
        let mut mk = json!({"container":{"type":"Matroska","supported":true,"recognized":true},"errors":[],"warnings":[],"attachments":[],"chapters":[],"global_tags":[],"track_tags":[],"tracks":[{"id":9,"type":"audio","properties":{"uid":TRACK,"number":5,"codec_id":"A_FLAC","language":iso,"audio_channels":2,"enabled_track":true,"default_track":true,"forced_track":false,"flag_commentary":false,"flag_hearing_impaired":false,"flag_visual_impaired":false,"flag_text_descriptions":false}}]});
        let mut ff = json!({"format":{"format_name":"matroska"},"chapters":[],"streams":[{"index":13,"codec_type":"audio","codec_name":"flac","channels":2,"channel_layout":"stereo","tags":{"language":iso},"disposition":{"default":1,"forced":0,"comment":0,"original":0,"hearing_impaired":0,"visual_impaired":0,"descriptions":0,"dub":0,"karaoke":0,"lyrics":0,"captions":0}}]});
        if let Some(n) = name {
            fields.push((NAME, n.as_bytes().to_vec()));
            mk["tracks"][0]["properties"]["track_name"] = json!(n);
            ff["streams"][0]["tags"]["title"] = json!(n);
        }
        Self {
            fields,
            other_entries: vec![],
            kind: 2,
            mk,
            ff,
        }
    }
    fn set(&mut self, id: u32, bytes: Option<&[u8]>) {
        self.fields.retain(|(n, _)| *n != id);
        if let Some(v) = bytes {
            self.fields.push((id, v.into()));
        }
    }
    fn entry(&self, uid: u64, number: u8) -> Vec<u8> {
        let mut bytes = [
            elem(UID, &uid.to_be_bytes()),
            elem(TRACK_NUMBER, &[number]),
            elem(0x83, &[self.kind]),
        ]
        .concat();
        for (id, v) in &self.fields {
            bytes.extend(elem(*id, v));
        }
        elem(ENTRY, &bytes)
    }
    fn add_audio(&mut self, iso: &str, name: Option<&str>) {
        let other = Self::new(iso, name);
        self.other_entries.extend(other.entry(8, 2));
        let mut mk = other.mk["tracks"][0].clone();
        let mut ff = other.ff["streams"][0].clone();
        mk["properties"]["number"] = json!(2);
        mk["properties"]["uid"] = json!(8);
        mk["properties"]["codec_id"] = json!("A_AAC");
        mk["id"] = json!(7);
        ff["codec_name"] = json!("aac");
        ff["index"] = json!(4);
        self.mk["tracks"].as_array_mut().unwrap().push(mk);
        self.ff["streams"].as_array_mut().unwrap().push(ff);
    }
    fn inspect(&self, policy: &CompiledPolicy, library: &str) -> (SourceIdentity, PolicyPlan) {
        let temp = Scratch::new();
        let path = temp.0.join("source");
        let mut entries = self.entry(TRACK, 5);
        entries.extend_from_slice(&self.other_entries);
        let bytes = doc(&entries);
        drop(temp.file("source", &bytes));
        let fd = File::open(&path).unwrap();
        let src = identity(&fd);
        let obs = read_observation(&fd, &src).unwrap();
        let (m, f) = (self.mk.to_string(), self.ff.to_string());
        let mk = Capture {
            source: &src,
            json: &m,
        };
        let ff = Capture {
            source: &src,
            json: &f,
        };
        let id = lib(library);
        let p = policy.plan_observation(&id, mk, ff, &obs).unwrap();
        if policy.resolve(&id).unwrap().normalize_audio_metadata {
            assert_eq!(
                policy.plan_captures(&id, mk, ff).unwrap().report().status,
                Status::Blocked
            );
        }
        if let Ok(inv) = build_inventory(mk, ff) {
            let both = MetadataEdit {
                uid: uid(),
                name: Some("Japanese".into()),
                language: Some("jpn".into()),
                language_ietf: Some("ja".into()),
            };
            assert!(
                DisposableCopyTrial::authorize(&inv, LibraryKind::Movie, &src, &[both]).is_err()
            );
        }
        assert_eq!(std::fs::read(path).unwrap(), bytes);
        assert_eq!(identity(&fd), src);
        (src, p)
    }
}
#[test]
fn exact_joint_confirmation_guards_iso_and_rejects_stale_or_partial_requests() {
    let policy = compile_policy(CONFIG.as_bytes()).unwrap();
    for (iso, tag, title) in [("jpn", "ja", "Japanese"), ("eng", "en", "English")] {
        for incumbent in [None, Some("FLAC")] {
            let (src, plan) = Fixture::new(iso, incumbent).inspect(&policy, "unit");
            let id = lib("unit");
            let revision = policy.revision();
            let keep = [uid()];
            let t = target(iso, tag, title);
            let r = plan.report();
            assert_eq!(
                (r.status, r.operation),
                (Status::Assessed, Some(Operation::MetadataOnly)),
                "{}",
                serde_json::to_string(r).unwrap()
            );
            let compare = |src, rev, id, keep: &[TrackUid], t: &AudioMetadataTarget| {
                plan.compare_audio_metadata(src, rev, id, keep, t)
            };
            assert_eq!(
                compare(&src, revision, &id, &keep, &t),
                Some(AudioMetadataDelta {
                    uid: uid(),
                    unchanged_iso: iso,
                    insert_bcp47: tag,
                    old_name: incumbent,
                    set_name: title
                })
            );
            let other = SourceIdentity {
                ctime_ns: src.ctime_ns + 1,
                ..src
            };
            let child = lib("child");
            for mismatch in [
                compare(&other, revision, &id, &keep, &t),
                compare(&src, "stale", &id, &keep, &t),
                compare(&src, revision, &child, &keep, &t),
                compare(&src, revision, &id, &[], &t),
            ] {
                assert!(mismatch.is_none());
            }
            for wrong in [
                target("", tag, title),
                target(iso, "", title),
                target(iso, tag, ""),
                target(iso, "ja-JP", title),
                AudioMetadataTarget {
                    uid: TrackUid(7.try_into().unwrap()),
                    ..target(iso, tag, title)
                },
            ] {
                assert!(compare(&src, revision, &id, &keep, &wrong).is_none());
            }
        }
    }
}
#[test]
fn fixed_point_is_a_fresh_noop_not_permission_to_replay() {
    let policy = compile_policy(CONFIG.as_bytes()).unwrap();
    let mut f = Fixture::new("jpn", Some("Japanese"));
    f.set(IETF, Some(b"ja"));
    f.mk["tracks"][0]["properties"]["language_ietf"] = json!("ja");
    let (src, p) = f.inspect(&policy, "unit");
    assert_eq!(
        (p.report().status, p.report().operation),
        (Status::Assessed, Some(Operation::Noop))
    );
    assert!(
        p.compare_audio_metadata(
            &src,
            policy.revision(),
            &lib("unit"),
            &[uid()],
            &target("jpn", "ja", "Japanese")
        )
        .is_none()
    );
}
#[test]
fn local_switch_changes_revision_but_does_not_inherit_or_change_old_wire() {
    let enabled = compile_policy(CONFIG.as_bytes()).unwrap();
    let disabled = compile_policy(
        CONFIG
            .replace("normalize_audio_metadata=true\n", "")
            .as_bytes(),
    )
    .unwrap();
    assert_ne!(enabled.revision(), disabled.revision());
    assert!(
        enabled
            .resolve(&lib("unit"))
            .unwrap()
            .normalize_audio_metadata
    );
    for (p, id) in [(&enabled, "child"), (&enabled, "off"), (&disabled, "unit")] {
        assert!(!p.resolve(&lib(id)).unwrap().normalize_audio_metadata);
        let (src, plan) = Fixture::new("jpn", None).inspect(p, id);
        assert_eq!(plan.report().operation, Some(Operation::MetadataOnly));
        assert!(
            plan.compare_audio_metadata(
                &src,
                p.revision(),
                &lib(id),
                &[uid()],
                &target("jpn", "ja", "Japanese")
            )
            .is_none()
        );
        let wire = serde_json::to_string(plan.report()).unwrap();
        assert!(
            !wire.contains("normalize_audio_metadata")
                && !wire.contains("Japanese")
                && !wire.contains("joint_audio")
        );
    }
}
#[test]
fn collisions_second_targets_and_global_reviews_cannot_select_a_subset() {
    let t = target("jpn", "ja", "Japanese");
    for (other_language, name, collision) in [
        ("jpn", None, true),
        ("jpn", Some("Japanese"), true),
        ("eng", None, false),
    ] {
        let policy = compile_policy(CONFIG.as_bytes()).unwrap();
        let mut file = Fixture::new("jpn", None);
        file.add_audio(other_language, name);
        let (s, p) = file.inspect(&policy, "unit");
        assert_eq!(
            p.report().status,
            Status::Review,
            "{other_language} {name:?}: {}",
            serde_json::to_string(p.report()).unwrap()
        );
        if collision {
            assert!(
                p.report()
                    .reviews
                    .iter()
                    .any(|r| r.reason == "name_collision"),
                "{}",
                serde_json::to_string(p.report()).unwrap()
            );
        }
        assert!(
            p.compare_audio_metadata(
                &s,
                policy.revision(),
                &lib("unit"),
                &[uid(), TrackUid(8.try_into().unwrap())],
                &t
            )
            .is_none()
        );
    }
    let config = CONFIG.replace(
        "[profiles.local]",
        "[profiles.local]\nprefer_original_audio=true",
    );
    let policy = compile_policy(config.as_bytes()).unwrap();
    let (s, p) = Fixture::new("jpn", None).inspect(&policy, "unit");
    assert_eq!(p.report().status, Status::Review);
    assert!(
        p.report()
            .reviews
            .iter()
            .any(|r| r.reason == "original_not_unique_or_unverified")
    );
    assert!(
        p.compare_audio_metadata(&s, policy.revision(), &lib("unit"), &[uid()], &t)
            .is_none()
    );
}
#[test]
fn joint_selection_never_normalizes_defaults_padding_conflicts_or_roles() {
    let policy = compile_policy(CONFIG.as_bytes()).unwrap();
    let deny = |f: Fixture| {
        let (src, p) = f.inspect(&policy, "unit");
        assert_ne!(
            p.report().status,
            Status::Assessed,
            "{}",
            serde_json::to_string(p.report()).unwrap()
        );
        assert!(
            p.compare_audio_metadata(
                &src,
                policy.revision(),
                &lib("unit"),
                &[uid()],
                &target("jpn", "ja", "Japanese")
            )
            .is_none()
        );
    };
    for (field, raw) in [
        (ISO, None),
        (ISO, Some(&b""[..])),
        (ISO, Some(b"\0")),
        (ISO, Some(b"jpn\0")),
        (ISO, Some(b"JPN")),
        (ISO, Some(b"eng")),
        (IETF, Some(b"")),
        (IETF, Some(b"ja-JP")),
        (NAME, Some(b"FLAC\0")),
        (0x55ae, Some(&[0])),
        (0x55af, None),
        (0x55ac, Some(&[1])),
    ] {
        let mut f = Fixture::new("jpn", Some("FLAC"));
        f.set(field, raw);
        deny(f);
    }
    for n in ["", " FLAC ", "Commentary", "FLAC Original", "Private title"] {
        deny(Fixture::new("jpn", Some(n)));
    }
    let mut f = Fixture::new("eng", None);
    f.set(ISO, Some(b""));
    f.set(IETF, Some(b"en"));
    f.mk["tracks"][0]["properties"]["language_ietf"] = json!("en");
    deny(f);
    deny(Fixture::new("spa", None));
    deny(Fixture::new("jpn", Some("Japanese"))); // only BCP47 pending
    let mut f = Fixture::new("jpn", Some("FLAC"));
    f.set(IETF, Some(b"ja"));
    f.mk["tracks"][0]["properties"]["language_ietf"] = json!("ja");
    deny(f); // only name pending
    let mut f = Fixture::new("jpn", None);
    f.ff["streams"][0]["tags"]["title"] = json!("");
    deny(f);
    let mut f = Fixture::new("jpn", Some("FLAC"));
    f.ff["streams"][0]["tags"]
        .as_object_mut()
        .unwrap()
        .remove("title");
    deny(f);
    let mut f = Fixture::new("jpn", None);
    f.ff["streams"][0]["tags"]["language"] = json!("ja-JP");
    deny(f);
    let mut f = Fixture::new("jpn", None);
    f.mk["tracks"][0]["properties"]["uid"] = json!(8);
    deny(f);
    let mut f = Fixture::new("jpn", None);
    f.mk["global_tags"] = json!([{"num_entries":1}]);
    deny(f);
    let mut f = Fixture::new("jpn", None);
    f.mk["tracks"][0]["properties"]["codec_id"] = json!("S_TEXT/UTF8");
    f.mk["tracks"][0]["type"] = json!("subtitles");
    f.ff["streams"][0]["codec_type"] = json!("subtitle");
    f.ff["streams"][0]["codec_name"] = json!("subrip");
    f.kind = 17;
    deny(f);
}
