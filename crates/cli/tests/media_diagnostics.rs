//! Linux-only CLI contracts with pinned synthetic inputs and two private test tools.
#![cfg(target_os = "linux")]

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};

const MKV: &str = r#"{"container":{"type":"Matroska","supported":true,"recognized":true},"errors":[],"warnings":[],"tracks":[{"id":9,"type":"audio","properties":{"uid":70,"codec_id":"A_MPEG/L3"}}],"attachments":[],"chapters":[],"global_tags":[],"track_tags":[]}"#;
const FF: &str = r#"{"format":{"format_name":"matroska,webm"},"chapters":[],"streams":[{"index":11,"codec_type":"audio","codec_name":"mp3"}]}"#;
const LINE: &str = "[mp3float @ 0xDEad0123] Header missing";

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
            "apsis-probe-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let fx = Self(root);
        fs::write(
            fx.0.join("source"),
            b"\x1a\x45\xdf\xa3\x8b\x42\x82\x88matroska",
        )
        .unwrap();
        fx.tool("mkvmerge", MKV, "", "");
        fx.tool("ffprobe", FF, "", "");
        fx
    }
    fn tool(&self, name: &str, stdout: &str, stderr: &str, tail: &str) {
        let path = self.0.join(name);
        assert!(!stdout.contains('\'') && !stderr.contains('\''));
        fs::write(
            &path,
            format!("#!/bin/sh\nprintf '%s' '{stdout}'\nprintf '%s' '{stderr}' >&2\n{tail}\n"),
        )
        .unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    fn run(&self, mode: &[&str], code: i32) -> Value {
        let out = Command::new(env!("CARGO_BIN_EXE_apsis"))
            .env("PATH", &self.0)
            .args(mode)
            .arg(self.0.join("source"))
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code));
        assert_eq!(out.stderr.as_slice(), b"");
        assert!(!String::from_utf8_lossy(&out.stdout).contains("DEad0123"));
        let envelope: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(envelope["ok"], code == 0);
        if code != 0 {
            assert!(envelope.get("result").is_none());
        }
        envelope
    }
    fn media(&self, code: i32) -> Value {
        self.run(&["inspect", "--media-v1", "movie"], code)
    }
}

#[test]
fn exact_standalone_ffprobe_diagnostic_is_tied_to_checked_source() {
    let fx = Fixture::new();
    let file = fx.0.join("source").metadata().unwrap();
    let ns = |s, n| (i128::from(s) * 1_000_000_000 + i128::from(n)).to_string();
    let source = json!({"device":file.dev().to_string(),"inode":file.ino().to_string(),"size":file.size().to_string(),"mtime_ns":ns(file.mtime(), file.mtime_nsec()),"ctime_ns":ns(file.ctime(), file.ctime_nsec())});
    for suffix in ["\n", "\r\n", ""] {
        fx.tool("ffprobe", FF, &format!("{LINE}{suffix}"), "");
        let err = &fx.media(5)["error"];
        assert_eq!(err["code"], "media_failed");
        assert_eq!(err["probe_blocker"], "mp3_header_missing");
        assert_eq!(err["source"], source);
    }
    // The legacy query still tolerates stderr on success.
    assert_eq!(
        fx.run(&["inspect"], 0)["result"]["audio"][0]["codec"],
        "mp3"
    );
    fx.tool("ffprobe", &FF.replace("\"mp3\"", "\"opus\""), LINE, "");
    fx.tool("mkvmerge", &MKV.replace("A_MPEG/L3", "A_OPUS"), "", "");
    let error = &fx.media(5)["error"];
    assert_eq!(error["code"], "media_failed");
    assert!(error.get("probe_blocker").is_none());
}

#[test]
fn mixed_process_or_metadata_evidence_is_never_promoted() {
    let fx = Fixture::new();
    let check = |code| {
        let err = &fx.media(5)["error"];
        assert_eq!(err["code"], code);
        assert!(err.get("source").is_none() && err.get("probe_blocker").is_none());
        if code == "media_failed" {
            assert_eq!(
                err,
                &json!({"code":"media_failed", "message":"A metadata tool failed or reported diagnostics."})
            );
        }
    };
    for (out, diag, tail, code) in [
        (FF, format!("{LINE}\nprivate\n"), "", "media_failed"),
        (FF, format!("private\n{LINE}"), "", "media_failed"),
        (FF, format!("{LINE}\n{LINE}\n"), "", "media_failed"),
        (FF, LINE.replace("0xDEad0123", "0xG"), "", "media_failed"),
        (FF, LINE.replace("0xDEad0123", "0x"), "", "media_failed"),
        (
            FF,
            LINE.replace("0xDEad0123", "0x11111111111111111"),
            "",
            "media_failed",
        ),
        (FF, LINE.replace("mp3float", "h264"), "", "media_failed"),
        (FF, LINE.to_string(), "exit 1", "media_failed"),
        (FF, LINE.to_string(), "printf '\\377' >&2", "media_failed"),
        (
            FF,
            format!("{LINE}{}", "x".repeat(65_536)),
            "",
            "media_limit",
        ),
        ("{}", LINE.to_string(), "", "media_failed"),
        ("{", LINE.to_string(), "", "media_failed"),
        ("", LINE.to_string(), "printf '\\377'", "media_failed"),
        ("{}", String::new(), "", "media_metadata"),
        (
            FF,
            LINE.to_string(),
            "printf x >> /proc/self/fd/0",
            "source_changed",
        ),
    ] {
        fx.tool("ffprobe", out, &diag, tail);
        check(code);
    }
    fx.tool("ffprobe", FF, LINE, "");
    fx.tool("mkvmerge", MKV, LINE, "");
    check("media_failed");
    fx.tool(
        "mkvmerge",
        &MKV.replace("\"warnings\":[]", "\"warnings\":[\"private\"]"),
        "",
        "",
    );
    check("media_failed");
}

#[test]
fn unknown_codec_names_an_existing_engine_block_without_replacing_policy() {
    let fx = Fixture::new();
    for codec in [
        None,
        Some(json!(null)),
        Some(json!("unknown")),
        Some(json!("")),
        Some(json!(7)),
    ] {
        let mut ff: Value = serde_json::from_str(FF).unwrap();
        let row = ff["streams"][0].as_object_mut().unwrap();
        row.remove("codec_name");
        if let Some(value) = &codec {
            row.insert("codec_name".into(), value.clone());
        }
        fx.tool("ffprobe", &ff.to_string(), "", "");
        let r = &fx.media(0)["result"];
        assert_eq!(r["policy"]["result"]["status"], "blocked");
        assert!(r["policy"]["result"].get("by_uid").is_none());
        assert!(
            r["manifest"]["inventory"]["blockers"]
                .as_array()
                .unwrap()
                .iter()
                .any(|b| b["code"] == "missing_evidence"
                    && b["field"] == "ffprobe.streams[0].codec_name")
        );
        if codec == Some(json!(7)) {
            assert!(r.get("probe_blocker").is_none());
        } else {
            assert_eq!(r["probe_blocker"], "unknown_stream_codec");
        }
    }
    // A real codec blocker never suppresses unrelated engine blockers.
    let ff = FF.replace(",\"codec_name\":\"mp3\"", "");
    fx.tool("ffprobe", &ff, "", "");
    fx.tool(
        "mkvmerge",
        &MKV.replace("\"warnings\":[]", "\"warnings\":[\"other\"]"),
        "",
        "",
    );
    let r = &fx.media(0)["result"];
    assert_eq!(r["probe_blocker"], "unknown_stream_codec");
    assert!(
        r["manifest"]["inventory"]["blockers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["field"] == "mkvmerge.warnings")
    );
    fx.tool("mkvmerge", MKV, "", "");
    // The engine, not the CLI, knows that an attachment/cover need not have codec_name.
    for stream in [
        json!({"index":7,"codec_type":"attachment"}),
        json!({"index":7,"codec_type":"video","disposition":{"attached_pic":1}}),
    ] {
        let mut ff: Value = serde_json::from_str(FF).unwrap();
        ff["streams"].as_array_mut().unwrap().push(stream);
        fx.tool("ffprobe", &ff.to_string(), "", "");
        assert!(fx.media(0)["result"].get("probe_blocker").is_none());
    }
}
