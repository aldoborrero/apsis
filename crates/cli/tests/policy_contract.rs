//! Synthetic Linux CLI + engine parity; no external media, plugin or service.
#![cfg(target_os = "linux")]
#[path = "policy_contract/entries.rs"]
mod entries;
#[path = "policy_contract/native.rs"]
mod native;
use apsis_engine::{
    media::model::{Capture, SourceIdentity},
    policy,
};
use entries::{element, media};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

const CONFIG: &str = include_str!("../../../examples/unmanic/apsis.toml");
const MKV: &str = r#"{"container":{"type":"Matroska","supported":true,"recognized":true},"errors":[],"warnings":[],"tracks":[{"id":9,"type":"video","properties":{"uid":70,"number":3,"codec_id":"V_AV1","track_name":"PRIVATE_TITLE"}}],"attachments":[],"chapters":[],"global_tags":[],"track_tags":[]}"#;
const FF: &str = r#"{"format":{"format_name":"matroska,webm","filename":"PRIVATE_PATH"},"chapters":[],"streams":[{"index":11,"codec_type":"video","codec_name":"av1","height":720,"color_transfer":"bt709","tags":{"title":"PRIVATE_TITLE"},"disposition":{"attached_pic":0}}]}"#;
const MEDIA: &str = "-PRIVATE_MEDIA";
const EXPLAIN: &[&str] = &[
    "explain",
    "--config",
    "config",
    "--library",
    "kids",
    "--",
    MEDIA,
];
struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Fixture {
    fn new() -> Self {
        static ID: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "apsis-query-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        let fx = Self(root);
        fs::write(
            fx.0.join(MEDIA),
            media(70, 1, &[element(&[0x53, 0x6e], b"PRIVATE_TITLE")]),
        )
        .unwrap();
        fx.config(CONFIG);
        fx.tool("mkvmerge", MKV, "");
        fx.tool("ffprobe", FF, "");
        fx
    }
    fn config(&self, bytes: impl AsRef<[u8]>) {
        fs::write(self.0.join("config"), bytes).unwrap();
    }
    fn tool(&self, tool: &str, stdout: &str, tail: &str) {
        let path = self.0.join(tool);
        // Both children receive the pinned fd, not the name. No PATH helpers.
        fs::write(&path, format!("#!/bin/sh\nfor last do :; done\n[ \"$last\" = /proc/self/fd/0 ] || exit 1\nprintf '%s\\n' {tool} >> \"${{0%/*}}/calls\"\nprintf '%s' '{stdout}'\n{tail}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    fn calls(&self) -> String {
        fs::read_to_string(self.0.join("calls")).unwrap_or_default()
    }
    fn run(&self, args: &[&str], exit: i32) -> (String, Value) {
        self.run_with_path(args, exit, self.0.as_os_str())
    }
    fn run_with_path(&self, args: &[&str], exit: i32, path: &std::ffi::OsStr) -> (String, Value) {
        let out = Command::new(env!("CARGO_BIN_EXE_apsis"))
            .current_dir(&self.0)
            .env("PATH", path)
            .arg("policy")
            .args(args)
            .output()
            .unwrap();
        let wire = String::from_utf8(out.stdout).unwrap();
        assert_eq!(out.status.code(), Some(exit), "{wire}");
        assert_eq!(out.stderr.as_slice(), b"");
        assert!(wire.ends_with('\n') && wire.lines().count() == 1);
        for secret in [
            "PRIVATE_",
            "Inglés",
            "bt709",
            "matroska,webm",
            "sensitive.invalid",
            "/proc/self/fd",
            "video.dynamic_range ==",
            "${",
            "DEad0123",
        ] {
            assert!(!wire.contains(secret), "{wire}");
        }
        let msg: Value = serde_json::from_str(&wire).unwrap();
        assert_eq!(msg["command"], "policy");
        assert_eq!(msg["schema_version"], 1);
        assert_eq!(msg["ok"], exit == 0);
        assert_eq!(msg.get("result").is_some(), exit == 0);
        assert_eq!(msg.get("error").is_some(), exit != 0);
        (wire, msg)
    }
}

#[test]
fn validate_admits_entire_document_and_never_touches_media() {
    let fx = Fixture::new();
    let validate = ["validate", "--config", "config"];
    let p = policy::compile_policy(CONFIG.as_bytes()).unwrap();
    let r = &fx.run(&validate, 0).1["result"];
    assert_eq!(
        r,
        &json!({"status":"valid","policy_version":1,"revision":p.revision(),"libraries":{"anime":"anime","documentaries":"documentaries","kids":"kids","movies":"movies","tv":"tv"}})
    );
    // Missing media cannot mask invalid config or unknown logical library.
    fs::remove_file(fx.0.join(MEDIA)).unwrap();
    for (doc, expected) in [
        ("[profiles.kids.audio]\n".to_owned(), "unsupported_version"),
        (
            format!("{CONFIG}\n[templates.orphan]\nscope='audio'\ntext='{{PRIVATE_SLOT}}'"),
            "invalid_document",
        ),
        (
            format!(
                "{CONFIG}\n[rules.orphan]\nscope='audio'\npriority=2\nwhen=\"audio.title == 'PRIVATE_RULE'\"\naction={{kind='request_review',reason='manual_check'}}"
            ),
            "unsupported_predicate",
        ),
        ("#".repeat(policy::DOCUMENT_BYTES + 1), "limit_exceeded"),
    ] {
        fx.config(doc);
        for cmd in [&validate[..], EXPLAIN] {
            let err = &fx.run(cmd, 4).1["error"];
            assert_eq!(err["code"], "policy_invalid");
            assert_eq!(err["diagnostic"]["code"], expected);
        }
    }
    fx.config(CONFIG);
    assert_eq!(
        fx.run(
            &[
                "explain",
                "--config",
                "config",
                "--library",
                "missing",
                "--",
                MEDIA
            ],
            4
        )
        .1["error"]["code"],
        "unknown_library"
    );
    for cmd in [
        &["validate", "--config", "config", MEDIA][..],
        &["explain", "--config", "config", "--", MEDIA],
        &[
            "explain",
            "--config",
            "config",
            "--library",
            "kids",
            "--facts",
            "PRIVATE_FIXTURE",
        ],
        &["validate", "--config", "config", "--config", "config"],
    ] {
        assert_eq!(fx.run(cmd, 2).1["error"]["code"], "usage");
    }
    assert_eq!(
        fx.run(
            &[
                "validate",
                "--config",
                "https://sensitive.invalid/PRIVATE_CONFIG"
            ],
            4
        )
        .1["error"]["code"],
        "policy_read"
    );
    assert_eq!(fx.calls(), "");
}

#[test]
fn explanation_is_exact_engine_wire_for_one_pair_on_the_checked_inode() {
    let fx = Fixture::new();
    let cfg=format!("{CONFIG}\n[rules.container]\nscope='file'\npriority=1\nwhen=\"file.container == 'matroska'\"\naction={{kind='request_review',reason='manual_check'}}\n").replace("[profiles.kids]","[profiles.kids]\nrules=['hdr','container']");
    fx.config(&cfg);
    let compiled = policy::compile_policy(cfg.as_bytes()).unwrap();
    let m = fs::metadata(fx.0.join(MEDIA)).unwrap();
    let ns = |s, n| i128::from(s) * 1_000_000_000 + i128::from(n);
    let source = SourceIdentity {
        device: m.dev(),
        inode: m.ino(),
        size: m.len(),
        mtime_ns: ns(m.mtime(), m.mtime_nsec()),
        ctime_ns: ns(m.ctime(), m.ctime_nsec()),
    };
    let obs = apsis_engine::media::validation::physical::read_observation(
        &fs::File::open(fx.0.join(MEDIA)).unwrap(),
        &source,
    )
    .unwrap();
    let e = compiled
        .evaluate_observation(
            &"kids".to_string().try_into().unwrap(),
            Capture {
                source: &source,
                json: MKV,
            },
            Capture {
                source: &source,
                json: FF,
            },
            &obs,
        )
        .unwrap();
    let (wire, resp) = fx.run(EXPLAIN, 0);
    let report = &resp["result"];
    assert_eq!(fx.calls(), "mkvmerge\nffprobe\n");
    assert_eq!(report["status"], "review");
    let trace = &report["explanation"];
    assert_eq!(trace["revision"], compiled.revision());
    assert_eq!(trace["lineage"], json!(["base", "tv", "kids"]));
    let expected = serde_json::to_string(policy::explain(&e)).unwrap();
    assert!(wire.contains(&format!("\"explanation\":{expected}")));
    assert_eq!(trace["trace_bytes"], expected.len());
    for rule in ["container", "hdr"] {
        assert!(
            trace["rows"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["rule"] == rule && r["predicate"] == "indeterminate")
        );
    }
    fx.config(cfg.replace("rules=['hdr','container']", "rules=[]"));
    assert_eq!(fx.run(EXPLAIN, 0).1["result"]["status"], "advisory");
    fx.tool(
        "mkvmerge",
        &MKV.replace("\"warnings\":[]", "\"warnings\":[\"PRIVATE_WARN\"]"),
        "",
    );
    let blocked = &fx.run(EXPLAIN, 0).1["result"];
    assert_eq!(blocked["status"], "blocked");
    assert!(blocked["explanation"]["blocker"].is_object());
    assert_eq!(fx.calls(), "mkvmerge\nffprobe\n".repeat(3));
}

#[test]
fn plan_is_one_pair_on_the_checked_inode_and_never_a_job() {
    let fx = Fixture::new();
    let mut args = EXPLAIN.to_vec();
    args[0] = "plan";
    let bytes = fs::read(fx.0.join(MEDIA)).unwrap();
    let m = fs::metadata(fx.0.join(MEDIA)).unwrap();
    let ns = |s, n| i128::from(s) * 1_000_000_000 + i128::from(n);
    let source = SourceIdentity {
        device: m.dev(),
        inode: m.ino(),
        size: m.len(),
        mtime_ns: ns(m.mtime(), m.mtime_nsec()),
        ctime_ns: ns(m.ctime(), m.ctime_nsec()),
    };
    let compiled = policy::compile_policy(CONFIG.as_bytes()).unwrap();
    let obs = apsis_engine::media::validation::physical::read_observation(
        &fs::File::open(fx.0.join(MEDIA)).unwrap(),
        &source,
    )
    .unwrap();
    let expected = compiled
        .plan_observation(
            &"kids".to_owned().try_into().unwrap(),
            Capture {
                source: &source,
                json: MKV,
            },
            Capture {
                source: &source,
                json: FF,
            },
            &obs,
        )
        .unwrap();
    let (wire, resp) = fx.run(&args, 0);
    assert!(wire.contains(&serde_json::to_string(expected.report()).unwrap()));
    let r = &resp["result"];
    assert_eq!(r["status"], "review");
    assert_eq!(r["plan_version"], 1);
    assert!(r["operation"].is_null());
    assert_eq!(r["capability"], "unverified");
    for key in [
        "output",
        "targets",
        "explanation",
        "source_probe",
        "argv",
        "apply",
        "command",
        "titles",
    ] {
        assert!(r.get(key).is_none());
    }
    assert_eq!(fx.calls(), "mkvmerge\nffprobe\n");
    let mut extra = args.clone();
    extra.insert(1, "--apply");
    assert_eq!(fx.run(&extra, 2).1["error"]["code"], "usage");
    let mut unknown = args.clone();
    unknown[4] = "missing";
    assert_eq!(fx.run(&unknown, 4).1["error"]["code"], "unknown_library");
    assert_eq!(fx.calls(), "mkvmerge\nffprobe\n");
    fx.config("policy_version=1\n[libraries]\nkids='p'\n[profiles.p]\n");
    assert_eq!(fx.run(&args, 0).1["result"]["operation"], "noop");
    fx.tool(
        "mkvmerge",
        &MKV.replace("\"warnings\":[]", "\"warnings\":[\"PRIVATE_WARNING\"]"),
        "",
    );
    let blocked = &fx.run(&args, 0).1["result"];
    assert_eq!(blocked["status"], "blocked");
    assert!(blocked["operation"].is_null());
    assert_eq!(blocked["reasons"], json!([]));
    assert_eq!(fx.calls(), "mkvmerge\nffprobe\n".repeat(3));
    assert_eq!(fs::read(fx.0.join(MEDIA)).unwrap(), bytes);
    assert_eq!(
        fs::metadata(fx.0.join(MEDIA)).unwrap().ctime_nsec(),
        m.ctime_nsec()
    );
    fx.tool("ffprobe", FF, "printf PRIVATE_DIAG >&2");
    assert_eq!(fx.run(&args, 5).1["error"]["code"], "media_failed");
}

#[test]
fn opt_in_codec_drift_reports_review_on_one_probe_pair() {
    let fx = Fixture::new();
    let mut m: Value = serde_json::from_str(MKV).unwrap();
    let mut f: Value = serde_json::from_str(FF).unwrap();
    let fields = (0xab..=0xaf)
        .map(|id| element(&[0x55, id], &[0]))
        .collect::<Vec<_>>();
    fs::write(fx.0.join(MEDIA), media(9_007_199_254_740_993, 1, &fields)).unwrap();
    f["streams"][0].as_object_mut().unwrap().remove("tags");
    m["tracks"][0]["properties"] = json!({"uid":9_007_199_254_740_993_u64,"number":3,"codec_id":"V_AV1","enabled_track":true,"default_track":true,"forced_track":false,"flag_commentary":false,"flag_original":false,"flag_hearing_impaired":false,"flag_visual_impaired":false,"flag_text_descriptions":false,"color_transfer_characteristics":1});
    f["streams"][0]["disposition"] = json!({"default":1,"forced":0,"comment":0,"original":0,"captions":0,"hearing_impaired":0,"visual_impaired":0,"descriptions":0,"attached_pic":0,"dub":0,"lyrics":0,"karaoke":0});
    fx.tool("mkvmerge", &m.to_string(), "");
    fx.tool("ffprobe", &f.to_string(), "");
    fx.config("policy_version=1\n[libraries]\nkids='p'\n[profiles.p]\nvideo={kind='encode_if_needed',codec='hevc',skip_codecs=[]}");
    let mut args = EXPLAIN.to_vec();
    args[0] = "plan";
    let (wire, resp) = fx.run(&args, 0);
    let report = &resp["result"];
    assert_eq!(report["operation"], "transcode");
    assert_eq!(report["status"], "review");
    assert_eq!(report["reasons"][0]["uid"], "9007199254740993");
    assert!(!wire.contains("hevc") && !wire.contains("av1"));
    assert_eq!(fx.calls(), "mkvmerge\nffprobe\n");
}

#[test]
fn instability_bad_header_and_diagnostics_are_terminal_and_redacted() {
    for (tool, stdout, expected_calls) in [
        ("mkvmerge", MKV, "mkvmerge\n"),
        ("ffprobe", FF, "mkvmerge\nffprobe\n"),
    ] {
        let fx = Fixture::new();
        fx.tool(tool, stdout, "printf x >> /proc/self/fd/0");
        assert_eq!(fx.run(EXPLAIN, 5).1["error"]["code"], "source_changed");
        assert_eq!(fx.calls(), expected_calls);
    }
    let fx = Fixture::new();
    fx.tool("ffprobe", FF, "printf PRIVATE_DIAG >&2");
    assert_eq!(fx.run(EXPLAIN, 5).1["error"]["code"], "media_failed");
    fx.tool(
        "mkvmerge",
        &MKV.replace("video", "audio").replace("V_AV1", "A_MPEG/L3"),
        "",
    );
    fx.tool(
        "ffprobe",
        &FF.replace("video", "audio").replace("av1", "mp3"),
        "printf '[mp3float @ 0xDEad0123] Header missing' >&2",
    );
    let err = &fx.run(EXPLAIN, 5).1["error"];
    assert_eq!(err["code"], "media_failed");
    assert_eq!(err.as_object().unwrap().len(), 2);
    fs::write(fx.0.join(MEDIA), "PRIVATE_NOT_MATROSKA").unwrap();
    assert_eq!(fx.run(EXPLAIN, 5).1["error"]["code"], "media_type");
    assert_eq!(fx.calls(), "mkvmerge\nffprobe\n".repeat(2));
}
