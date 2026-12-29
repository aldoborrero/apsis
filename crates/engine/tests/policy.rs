#![cfg(unix)]
use apsis_engine::media::policy::select;
use serde_json::json;
use std::fmt::Write;

const SAMPLE: &str = include_str!("../../../specs/010-media-policy/reference.toml");

#[test]
fn explicit_libraries_and_exact_revision() {
    for (library, origin, first) in [
        ("movies", "cinema", "es"),
        ("tv", "cinema", "es"),
        ("documentaries", "cinema", "es"),
        ("kids", "family", "es"),
        ("anime", "anime", "ja"),
    ] {
        let p = json!(select(SAMPLE, library).unwrap());
        assert_eq!(p["priority"]["origin"], origin);
        assert_eq!(p["priority"]["value"][0], first);
        assert_eq!(p["revision"].as_str().unwrap().len(), 64);
        assert_ne!(
            p["revision"],
            json!(select(&format!("{SAMPLE}\n"), library).unwrap())["revision"]
        );
    }
    assert!(select(SAMPLE, "unknown").is_err());
}

#[test]
fn validation_covers_unselected_paths_and_limits() {
    for tail in [
        "extends='missing'",
        "extends='bad'",
        "priority=['es','es']",
        "priority=['xx']",
        "rules=[{when='true',priority=[]}]",
        "rules=[{above_bytes=-1,priority=[]}]",
        "joint=true\nextra=1",
    ] {
        assert!(
            select(&format!("{SAMPLE}\n[profiles.bad]\n{tail}"), "tv").is_err(),
            "{tail}"
        );
    }
    assert!(select(&format!("{SAMPLE}#{}", "x".repeat(65536)), "tv").is_err());
    for n in [8, 9] {
        let rules = "{above_bytes=0,priority=[]},".repeat(n);
        assert_eq!(
            select(&format!("{SAMPLE}\nrules=[{rules}]"), "movies").is_ok(),
            n == 8
        );
    }
    let mut doc = SAMPLE.to_owned();
    let mut parent = "cinema".to_owned();
    for depth in 2..=9 {
        writeln!(doc, "\n[profiles.p{depth}]\nextends='{parent}'").unwrap();
        assert_eq!(select(&doc, "movies").is_ok(), depth <= 8);
        parent = format!("p{depth}");
    }
}

#[test]
fn explicit_empty_and_local_joint_only() {
    let doc = SAMPLE.replace(
        "[profiles.cinema]",
        "[profiles.cinema]\njoint=true\nprefer_original=true\nrules=[{above_bytes=1,priority=['ja']}]",
    ).replace("[profiles.series]", "[profiles.series]\npriority=[]\nrules=[]");
    let child = json!(select(&doc, "tv").unwrap());
    assert_eq!(child["priority"], json!({"value":[],"origin":"series"}));
    assert_eq!(child["rules"]["value"], json!([]));
    assert_eq!(child["prefer_original"]["origin"], "cinema");
    assert_eq!(child["joint"]["value"], false);
    assert_eq!(
        json!(select(&doc, "movies").unwrap())["joint"]["value"],
        true
    );
}
