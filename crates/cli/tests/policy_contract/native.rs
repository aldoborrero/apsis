use super::{EXPLAIN, FF, Fixture, MEDIA, MKV, Value, element, fs, json, media};

const CONFIG: &str = "policy_version=1\n[libraries]\nkids='p'\n[profiles.p]\naudio_title='label'\nrules=['spanish','english','cc']\n[naming.languages]\nes='Generic'\nen='English'\n[templates.label]\nscope='audio'\ntext='{language}'\n[rules.spanish]\nscope='audio'\npriority=10\nwhen=\"audio.language == 'es'\"\naction={kind='use_title',template='label'}\n[rules.english]\nscope='audio'\npriority=9\nwhen=\"audio.language == 'en'\"\naction={kind='use_title',template='label'}\n[rules.cc]\nscope='subtitle'\npriority=1\nwhen=\"subtitle.role == 'closed_captions'\"\naction={kind='request_review',reason='manual_check'}";
fn audio(iso: &str) -> (Value, Value) {
    let mut m: Value = serde_json::from_str(MKV).unwrap();
    let mut f: Value = serde_json::from_str(FF).unwrap();
    m["tracks"][0] = json!({"id":9,"type":"audio","properties":{"uid":70,"number":3,"codec_id":"A_AAC","language":iso,"audio_channels":2,"enabled_track":true,"default_track":true,"forced_track":false,"flag_commentary":false,"flag_hearing_impaired":false,"flag_visual_impaired":false,"flag_text_descriptions":false}});
    f["streams"][0] = json!({"index":11,"codec_type":"audio","codec_name":"aac","channels":2,"channel_layout":"stereo","tags":{"language":iso},"disposition":{"default":1,"forced":0,"comment":0,"original":0,"hearing_impaired":0,"visual_impaired":0,"descriptions":0,"dub":0,"karaoke":0,"lyrics":0,"captions":0}});
    (m, f)
}
fn tools(fx: &Fixture, m: &Value, f: &Value) {
    fx.tool("mkvmerge", &m.to_string(), "");
    fx.tool("ffprobe", &f.to_string(), "");
}
fn neutral() -> Vec<Vec<u8>> {
    [0xab, 0xac, 0xad, 0xaf]
        .map(|id| element(&[0x55, id], &[0]))
        .into()
}
fn query(fx: &Fixture, verb: &'static str) -> Value {
    let mut args = EXPLAIN.to_vec();
    args[0] = verb;
    fx.run(&args, 0).1["result"].clone()
}
fn predicate<'a>(e: &'a Value, rule: &str) -> &'a Value {
    &e["explanation"]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["rule"] == rule)
        .unwrap()["predicate"]
}

#[test]
fn probe_english_cannot_turn_omission_or_empty_element_into_a_declaration() {
    let fx = Fixture::new();
    fx.config(CONFIG);
    let (m, f) = audio("eng");
    tools(&fx, &m, &f);
    for (spelling, pred, operation) in [
        (None, "indeterminate", Value::Null),
        (Some(""), "indeterminate", Value::Null),
        (Some("eng"), "true", json!("metadata_only")),
    ] {
        let mut fields = neutral();
        if let Some(raw) = spelling {
            fields.push(element(&[0x22, 0xb5, 0x9c], raw.as_bytes()));
        }
        fs::write(fx.0.join(MEDIA), media(70, 2, &fields)).unwrap();
        let e = query(&fx, "explain");
        assert_eq!(predicate(&e, "english"), pred, "{e}");
        let p = query(&fx, "plan");
        assert_eq!(p["operation"], operation, "{p}");
        if spelling != Some("eng") {
            assert_eq!(p["status"], "review");
        }
    }
    assert_eq!(fx.calls(), "mkvmerge\nffprobe\n".repeat(6));
}
#[test]
fn generic_spanish_remains_a_base_fact_without_a_renderable_region() {
    let fx = Fixture::new();
    fx.config(CONFIG);
    let (m, f) = audio("spa");
    tools(&fx, &m, &f);
    let mut fields = neutral();
    fields.push(element(&[0x22, 0xb5, 0x9c], b"spa"));
    fs::write(fx.0.join(MEDIA), media(70, 2, &fields)).unwrap();
    let e = query(&fx, "explain");
    assert_eq!(predicate(&e, "spanish"), "true", "{e}");
    let p = query(&fx, "plan");
    assert_eq!(p["status"], "review");
    assert!(p["operation"].is_null());
    assert!(
        p["reviews"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["reason"] == "region_unconfirmed" && r["uid"] == "70")
    );
}
#[test]
fn caption_indications_do_not_supply_a_native_caption_bit() {
    let fx = Fixture::new();
    fx.config(CONFIG);
    let (mut m, mut f) = audio("eng");
    m["tracks"][0]["type"] = json!("subtitles");
    let props = &mut m["tracks"][0]["properties"];
    props["codec_id"] = json!("S_TEXT/UTF8");
    props["track_name"] = json!("CC");
    props["flag_original"] = json!(false);
    f["streams"][0]["codec_type"] = json!("subtitle");
    f["streams"][0]["codec_name"] = json!("subrip");
    f["streams"][0]["tags"]["title"] = json!("CC");
    f["streams"][0]["disposition"]["captions"] = json!(1);
    tools(&fx, &m, &f);
    let mut fields = neutral();
    fields.extend([
        element(&[0x22, 0xb5, 0x9c], b"eng"),
        element(&[0x53, 0x6e], b"CC"),
        element(&[0x55, 0xae], &[0]),
    ]);
    fs::write(fx.0.join(MEDIA), media(70, 17, &fields)).unwrap();
    let e = query(&fx, "explain");
    assert_eq!(predicate(&e, "cc"), "indeterminate", "{e}");
    let p = query(&fx, "plan");
    assert_eq!(p["status"], "review");
    assert!(p["operation"].is_null());
    assert!(
        p["reviews"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["reason"] == "unverified_role")
    );
}
#[test]
fn positive_forced_role_survives_only_with_bound_agreeing_declarations() {
    let fx = Fixture::new();
    fx.config(CONFIG.replace("'closed_captions'", "'forced'"));
    let (mut m, mut f) = audio("eng");
    m["tracks"][0]["type"] = json!("subtitles");
    let p = &mut m["tracks"][0]["properties"];
    p["codec_id"] = json!("S_TEXT/UTF8");
    p["forced_track"] = json!(true);
    p["flag_original"] = json!(false);
    f["streams"][0]["codec_type"] = json!("subtitle");
    f["streams"][0]["codec_name"] = json!("subrip");
    f["streams"][0]["disposition"]["forced"] = json!(1);
    tools(&fx, &m, &f);
    for forced in [1, 0] {
        let mut fields = neutral();
        fields.extend([
            element(&[0x22, 0xb5, 0x9c], b"eng"),
            element(&[0x55, 0xaa], &[forced]),
            element(&[0x55, 0xae], &[0]),
        ]);
        fs::write(fx.0.join(MEDIA), media(70, 17, &fields)).unwrap();
        let e = query(&fx, "explain");
        let p = query(&fx, "plan");
        if forced == 1 {
            assert_eq!(predicate(&e, "cc"), "true", "{e}");
            assert_eq!(p["status"], "review");
        } else {
            assert_eq!(p["blocker"]["code"], "invalid_projection");
            assert_eq!(e["status"], "blocked");
        }
        assert!(p["operation"].is_null());
    }
}

/// Positive control with decodable subtitle payload and *real* tools. Pinned
/// `MKVToolNix` omits legacy `eng` when redundant; the demuxer still reports it.
#[test]
#[ignore = "requires configured MKVToolNix and FFmpeg binaries"]
fn real_demuxer_default_is_not_a_declaration_but_explicit_bcp47_is() {
    use std::{env, os::unix::fs::MetadataExt, path::PathBuf, process::Command};
    let mkvtools = PathBuf::from(env::var_os("APSIS_TEST_MKVTOOLNIX_BIN").unwrap());
    let ffmpeg = PathBuf::from(env::var_os("APSIS_TEST_FFMPEG_BIN").unwrap());
    let path = env::join_paths([&mkvtools, &ffmpeg]).unwrap();
    let fx = Fixture::new();
    fx.config("policy_version=1\n[libraries]\nkids='p'\n[profiles.p]\nrules=['eng']\n[rules.eng]\nscope='subtitle'\npriority=5\nwhen=\"subtitle.language == 'en'\"\naction={kind='request_review',reason='manual_check'}");
    fs::write(
        fx.0.join("cue.srt"),
        "1\n00:00:00,000 --> 00:00:00,500\nPRIVATE_CUE\n",
    )
    .unwrap();
    let media = fx.0.join(MEDIA);
    for (legacy_only, pred, reason) in [
        (true, "indeterminate", "indeterminate_predicate"),
        (false, "true", "manual_check"),
    ] {
        let mut mk = Command::new(mkvtools.join("mkvmerge"));
        mk.current_dir(&fx.0).arg("--quiet");
        if legacy_only {
            mk.arg("--disable-language-ietf");
        }
        assert!(
            mk.arg("-o")
                .arg(&media)
                .args(["--language", "0:en", "cue.srt"])
                .status()
                .unwrap()
                .success()
        );
        let before = fs::read(&media).unwrap();
        let meta = media.metadata().unwrap();
        // Independent, historical inspect control; not an extra call *inside* policy.
        let i = Command::new(env!("CARGO_BIN_EXE_apsis"))
            .env("PATH", &path)
            .args(["inspect", "--media-v1", "movie"])
            .arg(&media)
            .output()
            .unwrap();
        assert!(i.status.success());
        let i: Value = serde_json::from_slice(&i.stdout).unwrap();
        let l = i["result"]["languages"]["by_uid"]
            .as_object()
            .unwrap()
            .values()
            .next()
            .unwrap();
        assert_eq!(l["iso639"], "eng");
        assert_eq!(l["probe_language"], "eng");
        let e = &fx.run_with_path(EXPLAIN, 0, &path).1["result"];
        assert_eq!(predicate(e, "eng"), pred, "{e}");
        let mut cmd = EXPLAIN.to_vec();
        cmd[0] = "plan";
        let p = &fx.run_with_path(&cmd, 0, &path).1["result"];
        assert_eq!(p["source"], e["explanation"]["source"]);
        assert_eq!(p["status"], "review");
        assert!(p["operation"].is_null());
        assert!(
            p["reviews"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["reason"] == reason)
        );
        let after = media.metadata().unwrap();
        assert_eq!(
            (after.ctime(), after.ctime_nsec(), after.mode()),
            (meta.ctime(), meta.ctime_nsec(), meta.mode())
        );
        assert_eq!(fs::read(&media).unwrap(), before);
    }
}

#[test]
fn layout_address_and_contradiction_fail_without_capture_only_fallback() {
    let fx = Fixture::new();
    let (m, f) = audio("eng");
    tools(&fx, &m, &f);
    for (uid, kind, field, expected) in [
        (71, 2, "eng", "incomplete_join"),
        (70, 17, "eng", "incomplete_join"),
        (70, 2, "fre", "invalid_projection"),
    ] {
        fs::write(
            fx.0.join(MEDIA),
            media(uid, kind, &[element(&[0x22, 0xb5, 0x9c], field.as_bytes())]),
        )
        .unwrap();
        for verb in ["plan", "explain"] {
            let p = query(&fx, verb);
            let r = p.get("explanation").unwrap_or(&p);
            assert_eq!(r["blocker"]["code"], expected, "{p}");
            assert_eq!(p["status"], "blocked");
        }
    }
    fs::write(fx.0.join(MEDIA), media(70, 2, &[])).unwrap();
    for number in [None, Some(9)] {
        let mut m = m.clone();
        let props = m["tracks"][0]["properties"].as_object_mut().unwrap();
        props.remove("number");
        if let Some(n) = number {
            props.insert("number".into(), json!(n));
        }
        tools(&fx, &m, &f);
        let p = query(&fx, "plan");
        assert_eq!(p["blocker"]["code"], "incomplete_join", "{p}");
    }
    let mut ambiguous = f.clone();
    let mut duplicate = ambiguous["streams"][0].clone();
    duplicate["index"] = json!(12);
    ambiguous["streams"].as_array_mut().unwrap().push(duplicate);
    tools(&fx, &m, &ambiguous);
    assert_eq!(query(&fx, "plan")["blocker"]["code"], "inventory");
    fs::write(
        fx.0.join(MEDIA),
        b"\x1a\x45\xdf\xa3\x8b\x42\x82\x88matroska",
    )
    .unwrap();
    assert_eq!(fx.run(EXPLAIN, 5).1["error"]["code"], "media_metadata");
    fs::write(fx.0.join(MEDIA), media(70, 2, &[])).unwrap();
    fs::hard_link(fx.0.join(MEDIA), fx.0.join("second-name")).unwrap();
    let error = &fx.run(EXPLAIN, 5).1["error"];
    assert_eq!(error["code"], "media_metadata");
    assert!(error["message"].as_str().unwrap().contains("single-link"));
}
