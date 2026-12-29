use apsis_shadow::{Expected, matches_inspection};

const RUN: &str = "00000000000000000000000000000001";
const CASE: &str = "00000000000000000000000000000002";
const PIN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const MESSAGE: &str = r#"{"kind":"inspect_v1","run":"00000000000000000000000000000001","case":"00000000000000000000000000000002","manifest":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","epoch":1}"#;

fn matches(bytes: &[u8]) -> bool {
    matches_inspection(
        bytes,
        false,
        Some(&Expected {
            run: RUN,
            case: CASE,
            manifest: PIN,
            epoch: 1,
        }),
    )
}

#[test]
fn exact_byte_limit_and_closed_shape() {
    assert!(matches(MESSAGE.as_bytes()));
    let mut padded = MESSAGE.as_bytes().to_vec();
    padded.resize(1024, b' ');
    assert!(matches(&padded));
    padded.push(b' ');
    assert!(!matches(&padded));
    assert!(!matches(&[0xff]));
    assert!(!matches(format!("{MESSAGE}{{}}").as_bytes()));
    assert!(!matches(
        format!(r#"["inspect_v1","{RUN}","{CASE}","{PIN}",1]"#).as_bytes()
    ));
    for extra in [
        r#""path":"private""#,
        r#""operation":"transcode""#,
        r#""epoch":1"#,
        r#""\u006bind":"inspect_v1""#,
    ] {
        assert!(!matches(format!("{{{extra},{}", &MESSAGE[1..]).as_bytes()));
    }
}

#[test]
fn no_fallback_or_unbound_delivery() {
    let expected = Expected {
        run: RUN,
        case: CASE,
        manifest: PIN,
        epoch: 1,
    };
    assert!(!matches_inspection(
        MESSAGE.as_bytes(),
        true,
        Some(&expected)
    ));
    assert!(!matches_inspection(MESSAGE.as_bytes(), false, None));
    for (from, to) in [
        ("inspect_v1", "inspect_v2"),
        ("inspect_v1", "Job"),
        (RUN, CASE),
        (CASE, RUN),
        (PIN, &"b".repeat(64)),
        (r#","epoch":1"#, ""),
        ("1}", "0}"),
        ("1}", "2}"),
        ("1}", "4294967296}"),
        ("1}", "1.0}"),
    ] {
        assert!(!matches(MESSAGE.replace(from, to).as_bytes()));
    }
}

#[test]
fn matching_but_malformed_pins_are_not_valid() {
    for run in ["abc", &"A".repeat(32), &"g".repeat(32)] {
        let expected = Expected {
            run,
            case: CASE,
            manifest: PIN,
            epoch: 1,
        };
        assert!(!matches_inspection(
            MESSAGE.replace(RUN, run).as_bytes(),
            false,
            Some(&expected)
        ));
    }
    for manifest in ["abc", &"A".repeat(64)] {
        let expected = Expected {
            run: RUN,
            case: CASE,
            manifest,
            epoch: 1,
        };
        assert!(!matches_inspection(
            MESSAGE.replace(PIN, manifest).as_bytes(),
            false,
            Some(&expected)
        ));
    }
}
