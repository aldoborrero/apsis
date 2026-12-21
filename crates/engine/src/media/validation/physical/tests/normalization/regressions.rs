//! Controls from independent review. Fixtures before/after are distinct reads, not edits.
use super::*;

fn policy(label: &str) -> CompiledPolicy {
    compile_policy(
        CONFIG
            .replace("ja='Japanese'", &format!("ja='{label}'"))
            .as_bytes(),
    )
    .unwrap()
}
fn satisfied(name: &str) -> Fixture {
    let mut f = Fixture::new("jpn", Some(name));
    f.set(IETF, Some(b"ja"));
    f.mk["tracks"][0]["properties"]["language_ietf"] = json!("ja");
    f
}
fn add_video(f: &mut Fixture, title: Option<&str>, idx: u32) {
    let mut v = Fixture::new("jpn", title);
    v.kind = 1;
    f.other_entries.extend(v.entry(8, 2));
    let mut mk = json!({"id":7,"type":"video","properties":{"uid":8,"number":2,"codec_id":"V_AV1","pixel_dimensions":"16x16","language":"jpn"}});
    let mut ff = json!({"index":idx,"codec_type":"video","codec_name":"av1","width":16,"height":16,"tags":{"language":"jpn"},"disposition":{"attached_pic":0}});
    if let Some(n) = title {
        mk["properties"]["track_name"] = json!(n);
        ff["tags"]["title"] = json!(n);
    }
    f.mk["tracks"].as_array_mut().unwrap().push(mk);
    f.ff["streams"].as_array_mut().unwrap().push(ff);
}

#[test]
fn full_uid_order_after_join_not_track_number_or_one_audio_window() {
    let p = policy("Japanese");
    let t = target("jpn", "ja", "Japanese");
    let keep = [uid(), TrackUid(8.try_into().unwrap())];
    for (index, mkv_reversed, agrees) in [
        (14, false, true),
        (4, false, false),
        (4, true, false),
        (14, true, false),
    ] {
        // Physical A,V; UID and TrackNumber are descending. FF global indices,
        // not row offsets in either probe (or the position in this array), define FF order.
        let mut f = Fixture::new("jpn", Some("FLAC"));
        add_video(&mut f, None, index);
        if mkv_reversed {
            f.mk["tracks"].as_array_mut().unwrap().reverse();
        }
        f.ff["streams"].as_array_mut().unwrap().reverse();
        let (s, plan) = f.inspect(&p, "unit");
        assert_eq!(
            plan.report().status,
            if agrees {
                Status::Assessed
            } else {
                Status::Review
            }
        );
        for (requested, allowed) in [(keep, agrees), ([keep[1], keep[0]], false)] {
            assert_eq!(
                plan.compare_audio_metadata(&s, p.revision(), &lib("unit"), &requested, &t)
                    .is_some(),
                allowed
            );
        }
        if !agrees {
            let mut out = satisfied("Japanese");
            add_video(&mut out, None, index);
            if mkv_reversed {
                out.mk["tracks"].as_array_mut().unwrap().reverse();
            }
            assert_ne!(
                out.inspect(&p, "unit").1.report().operation,
                Some(Operation::Noop)
            );
        }
    }
}

#[test]
fn unattributed_ff_stream_cannot_attest_a_complete_sequence_even_at_noop() {
    let p = policy("Japanese");
    let mut f = satisfied("Japanese");
    f.ff["streams"]
        .as_array_mut()
        .unwrap()
        .push(json!({"index":14,"codec_type":"attachment","codec_name":"ttf"}));
    let (_, plan) = f.inspect(&p, "unit");
    assert_ne!(plan.report().status, Status::Assessed);
    assert_ne!(plan.report().operation, Some(Operation::Noop));
}

#[test]
fn hypothetical_target_must_be_a_literal_fixed_point_for_the_same_policy() {
    for (label, expected) in [
        ("Café", true),
        ("Commentary", false),
        ("English", false),
        ("Latino", false),
        ("Not Original", false),
        ("Japanese ", false),
    ] {
        let p = if label.ends_with(' ') {
            compile_policy(
                CONFIG
                    .replace("text='{language}'", "text='{language} '")
                    .as_bytes(),
            )
            .unwrap()
        } else {
            policy(label)
        };
        let t = target("jpn", "ja", label);
        let (s, plan) = Fixture::new("jpn", Some("FLAC")).inspect(&p, "unit");
        assert_eq!(
            plan.compare_audio_metadata(&s, p.revision(), &lib("unit"), &[uid()], &t)
                .is_some(),
            expected,
            "{label}"
        );
        if !expected {
            assert_eq!(
                (plan.report().status, plan.report().operation),
                (Status::Review, None)
            );
            assert!(
                plan.report()
                    .reviews
                    .iter()
                    .any(|r| r.reason == "joint_target_not_stable")
            );
            assert!(plan.desired().unwrap().titles.is_empty());
        }
        let (_, after) = satisfied(label).inspect(&p, "unit");
        assert_eq!(
            after.report().status == Status::Assessed
                && after.report().operation == Some(Operation::Noop),
            expected,
            "{label}"
        );
    }
}

#[test]
fn rule_selected_name_uses_the_same_reservations_gates_and_literals() {
    let rule = "\n[templates.selected]\nscope='audio'\ntext='{language}'\n[rules.ja]\nscope='audio'\npriority=5\nwhen=\"audio.language == 'ja'\"\naction={kind='use_title',template='selected'}";
    let config = CONFIG.replace("audio_title='audio'", "rules=['ja']") + rule;
    for (name, other, ok) in [
        ("Café", None, true),
        ("Café", Some("CAFE\u{301}"), false),
        ("Commentary", None, false),
    ] {
        let p = compile_policy(
            config
                .replace("ja='Japanese'", &format!("ja='{name}'"))
                .as_bytes(),
        )
        .unwrap();
        let mut f = Fixture::new("jpn", Some("FLAC"));
        add_video(&mut f, other, 14);
        let (s, plan) = f.inspect(&p, "unit");
        let keep = [uid(), TrackUid(8.try_into().unwrap())];
        assert_eq!(
            plan.compare_audio_metadata(
                &s,
                p.revision(),
                &lib("unit"),
                &keep,
                &target("jpn", "ja", name)
            )
            .is_some(),
            ok
        );
        if other.is_some() {
            assert!(
                plan.report()
                    .reviews
                    .iter()
                    .any(|r| r.reason == "name_collision")
            );
        }
    }
}

#[test]
fn literal_satisfaction_is_stricter_than_presentation_or_reservation_equality() {
    let p = policy("Café");
    let nfd = "Cafe\u{301}";
    assert_ne!(nfd.as_bytes(), b"Caf\xc3\xa9");
    let f = satisfied(nfd);
    let (s, plan) = f.inspect(&p, "unit");
    assert_eq!(
        (plan.report().status, plan.report().operation),
        (Status::Review, None)
    );
    assert!(plan.desired().unwrap().titles.is_empty());
    assert!(
        plan.compare_audio_metadata(
            &s,
            p.revision(),
            &lib("unit"),
            &[uid()],
            &target("jpn", "ja", "Café")
        )
        .is_none()
    );
    let (_, legacy) = f.inspect(&p, "child");
    assert_eq!(
        (legacy.report().status, legacy.report().operation),
        (Status::Assessed, Some(Operation::Noop))
    );
}
