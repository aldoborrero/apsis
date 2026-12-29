#![cfg(target_os = "linux")]
use serde_json::{Value, json};
use std::{fs, os::unix::fs::DirBuilderExt, path::PathBuf, process::Command};

const SAMPLE: &str = include_str!("../../../specs/010-media-policy/reference.toml");
struct Lab(PathBuf);
impl Lab {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("apsis-policy-{}-{name}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        Self(dir)
    }
    fn query(&self, doc: &str, lib: &str, input: &[&str], code: i32) -> Value {
        fs::write(self.0.join("config.toml"), doc).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_apsis"))
            .current_dir(&self.0)
            .args(["policy", "--config", "config.toml", "--library", lib])
            .args(input)
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(code),
            "{} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }
}
impl Drop for Lab {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

impl Lab {
    fn generate(&self, titles: &[(&str, &str)], video: bool) {
        let mut cmd = Command::new("ffmpeg");
        cmd.current_dir(&self.0).args([
            "-nostdin",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=8000:cl=mono",
        ]);
        if video {
            cmd.args([
                "-f",
                "lavfi",
                "-i",
                "color=size=16x16:rate=1",
                "-map",
                "1:v",
                "-c:v",
                "ffv1",
            ]);
        }
        for (i, (lang, title)) in titles.iter().enumerate() {
            cmd.args(["-map", "0:a"])
                .arg(format!("-metadata:s:a:{i}"))
                .arg(format!("language={lang}"))
                .arg(format!("-metadata:s:a:{i}"))
                .arg(format!("title={title}"));
        }
        assert!(
            cmd.args([
                "-t",
                "0.1",
                "-threads",
                "1",
                "-c:a",
                "flac",
                "-disposition:a",
                "0",
                "in.mkv"
            ])
            .status()
            .unwrap()
            .success()
        );
    }
    fn advice(&self, doc: &str, lib: &str) -> Value {
        self.query(doc, lib, &["in.mkv"], 0)["result"].clone()
    }
}
#[test]
fn compliant_joint_review_and_failure() {
    let lab = Lab::new("clean");
    lab.generate(&[("jpn", "Japanese")], false);
    let result = lab.advice(SAMPLE, "movies");
    assert_eq!(result["advice"]["status"], "assessed", "{result}");
    assert_eq!(result["advice"]["operation"], "noop");
    let original = SAMPLE.replace(
        "[profiles.cinema]",
        "[profiles.cinema]\nprefer_original=true",
    );
    let review = lab.advice(&original, "movies");
    assert_eq!(review["advice"]["status"], "review");
    assert!(review["advice"]["operation"].is_null());
    let lab = Lab::new("technical");
    lab.generate(&[("jpn", "FLAC")], false);
    let joint = SAMPLE.replace("[profiles.cinema]", "[profiles.cinema]\njoint=true");
    let result = lab.advice(&joint, "movies");
    assert_eq!(result["advice"]["operation"], "metadata", "{result}");
    assert_eq!(result["advice"]["targets"][0]["language_ietf"], "ja");
    assert_eq!(result["advice"]["reasons"].as_array().unwrap().len(), 2);
    assert_eq!(result["manifest_gaps"].as_array().unwrap().len(), 5);
    assert_eq!(result["inventory"]["source"], result["languages"]["source"]);
    assert!(lab.advice(&joint, "tv")["advice"]["targets"][0]["language_ietf"].is_null());
    fs::write(lab.0.join("invalid"), b"invalid").unwrap();
    assert!(
        lab.query(SAMPLE, "movies", &["invalid"], 5)
            .get("result")
            .is_none()
    );
}
#[test]
fn ranking_rules_and_mixed_reasons() {
    let lab = Lab::new("mixed");
    lab.generate(&[("jpn", "FLAC"), ("spa", "Spanish")], true);
    let before = fs::read(lab.0.join("in.mkv")).unwrap();
    let result = lab.advice(SAMPLE, "movies");
    assert_eq!(result, lab.advice(SAMPLE, "movies"));
    let a = &result["advice"];
    assert_eq!(a["operation"], "transcode", "{result}");
    assert_eq!(a["reasons"].as_array().unwrap().len(), 3, "{a}");
    let anime = lab.advice(SAMPLE, "anime");
    assert_eq!(a["ranking"].as_array().unwrap().len(), 2);
    assert_ne!(a["ranking"], anime["advice"]["ranking"]);
    assert_eq!(a["status"], "review"); // Generic Spanish establishes a base, not a region.
    let rules = SAMPLE.replace(
        "[profiles.cinema]",
        "[profiles.cinema]\nrules=[{above_bytes=0,priority=['es']},{above_bytes=1,priority=['ja']}]",
    );
    let conditional = lab.advice(&rules, "movies");
    assert_eq!(conditional["advice"]["ranking"], anime["advice"]["ranking"]);
    assert_eq!(conditional["advice"]["rule"], 1);
    assert_eq!(fs::read(lab.0.join("in.mkv")).unwrap(), before);
}
#[test]
fn ties_unranked_and_remux() {
    let lab = Lab::new("order");
    lab.generate(
        &[
            ("jpn", "Japanese 1"),
            ("jpn", "Japanese 2"),
            ("ita", "Italian"),
            ("eng", "FLAC"),
        ],
        false,
    );
    let doc = SAMPLE.replace("[profiles.series]", "[profiles.series]\npriority=['en']");
    let result = lab.advice(&doc, "tv");
    let tracks = result["inventory"]["tracks"].as_array().unwrap();
    let mut order: Vec<_> = tracks.iter().map(|t| t["uid"].clone()).collect();
    order.rotate_right(1);
    assert_eq!(result["advice"]["ranking"], json!(order), "{result}");
    assert_eq!(result["advice"]["operation"], "remux");
    assert_eq!(result["advice"]["reasons"].as_array().unwrap().len(), 2);
    let empty = lab.advice(&doc.replace("['en']", "[]"), "tv");
    order.rotate_left(1);
    assert_eq!(empty["advice"]["ranking"], json!(order));
}

#[test]
fn missing_and_conflicting_language_never_authorize_targets() {
    for (name, lang, title) in [("missing", "und", "FLAC"), ("conflict", "jpn", "English")] {
        let lab = Lab::new(name);
        lab.generate(&[(lang, title)], false);
        let result = lab.advice(
            &SAMPLE.replace("[profiles.cinema]", "[profiles.cinema]\njoint=true"),
            "movies",
        );
        let a = &result["advice"];
        assert!(
            matches!(a["status"].as_str(), Some("review" | "blocked")),
            "{result}"
        );
        assert!(a["operation"].is_null());
        assert_eq!(a["targets"], json!([]));
    }
}

#[test]
fn late_physical_disagreement_erases_prior_drift() {
    let lab = Lab::new("alias");
    // mkvmerge normalizes the legacy spelling fra to fre. Do not lose the
    // literal discrepancy behind a shared normalized base.
    lab.generate(&[("jpn", "FLAC"), ("fra", "French")], true);
    let result = lab.advice(SAMPLE, "movies");
    let a = &result["advice"];
    assert_eq!(a["blocker"], "physical_metadata");
    assert!(a["operation"].is_null());
    assert_eq!(a["targets"], json!([]));
    assert_eq!(a["reasons"], json!([]));
}

#[test]
fn ambiguity_suppresses_every_suggestion() {
    let lab = Lab::new("blocked");
    lab.generate(&[("jpn", "FLAC"), ("jpn", "FLAC")], true);
    let result = lab.advice(SAMPLE, "movies");
    let a = &result["advice"];
    assert_eq!(a["status"], "blocked", "{result}");
    assert!(a["operation"].is_null());
    assert_eq!(a["targets"], json!([]));
    assert_eq!(a["ranking"], json!([]));
}

#[test]
fn selection_precedes_access() {
    let lab = Lab::new("validation");
    assert_eq!(
        lab.query(SAMPLE, "tv", &[], 0)["result"]["policy"]["priority"]["origin"],
        "cinema"
    );
    for (doc, library, reason) in [
        (SAMPLE, "unknown", "unknown_library"),
        (
            "version=1\n[libraries]\nx='a'\n[profiles.a]\nextends='a'",
            "x",
            "cycle",
        ),
        (
            "version=1\n[libraries]\nx='a'\n[profiles.a]\nrules=[{above_bytes=-1,priority=[]}]",
            "x",
            "invalid_rule",
        ),
    ] {
        let result = lab.query(doc, library, &["missing.mkv"], 4);
        assert_eq!(result["error"]["code"], reason);
        assert!(result.get("result").is_none());
    }
    assert_eq!(
        lab.query(SAMPLE, "tv", &["missing.mkv"], 3)["error"]["code"],
        "input"
    );
}
