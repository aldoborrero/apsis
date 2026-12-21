use super::*;
use serde_json::json;

#[tokio::test]
#[ignore = "private CPU content controls, requires the pinned tools"]
async fn equal_shape_is_not_equal_content() {
    let specimen = checked(Specimen::new(Flavor::Ordinary).await);
    let src = checked(specimen.pin());
    let source_bytes = fixture::bytes(&src.file);
    for flavor in [Flavor::DifferentTone, Flavor::DifferentPicture] {
        let other = checked(Specimen::new(flavor).await);
        let other = checked(other.pin());
        let result = checked(witness::compare(&src.file, &other.file).await);
        assert_eq!(
            result.same_picture_timeline,
            flavor == Flavor::DifferentTone
        );
        assert_eq!(
            result.same_audio_packets,
            flavor == Flavor::DifferentPicture
        );
        checked(other.check());
    }
    checked(src.check());
    assert_eq!(source_bytes, fixture::bytes(&src.file));
    println!(
        "Two real negative controls: changed tone / same decoded picture; changed picture / same audio packet witnesses."
    );
}

#[tokio::test]
#[ignore = "private CPU evidence mutations only; neither encodes nor creates a DV bitstream"]
async fn unsupported_and_stale_evidence_never_reaches_encoder() {
    let policy = compile_policy(CONFIG).unwrap();
    let lib = "x".to_owned().try_into().unwrap();
    let specimen = checked(Specimen::new(Flavor::Ordinary).await);
    let src = checked(specimen.pin());
    let source_bytes = fixture::bytes(&src.file);
    let snap = checked(snapshot(&src.file, &src.source, || src.check(), &policy, &lib).await);
    let inv = &snap.manifest.inventory;
    assert!(exact_recipe(inv));
    let mut stale = inv.clone();
    stale.source.mtime_ns += 1;
    assert!(matches!(cpu_sample(&src, &stale).await, Err(Error::Input)));
    let variants: &[fn(&mut Inventory)] = &[
        |i| {
            i.streams[0].ffprobe.0.insert(
                "side_data_list".into(),
                json!([{"side_data_type":"DOVI configuration record"}]),
            );
        },
        |i| i.tracks[0].mkvmerge.0.get_mut("properties").unwrap()["color_max_cll"] = json!(1000),
        |i| {
            i.streams[0].ffprobe.0.remove("color_transfer");
        },
        |i| i.tracks[1].mkvmerge.0.get_mut("properties").unwrap()["language_ietf"] = json!("es-ES"),
        |i| i.tracks[1].mkvmerge.0.get_mut("properties").unwrap()["flag_commentary"] = json!(true),
        |i| {
            i.tracks[1].uid = Some(VIDEO);
        },
        |i| i.tracks[0].mapping = Mapping::Conflict,
        |i| {
            i.tracks.pop();
        },
    ];
    for mutate in variants {
        let mut bad = inv.clone();
        mutate(&mut bad);
        assert!(!exact_recipe(&bad));
    }
    for k in ["attachments", "chapters", "track_tags", "global_tags"] {
        let mut bad = inv.clone();
        bad.mkvmerge.0.insert(k.into(), json!([{}]));
        assert!(!exact_recipe(&bad));
        bad.mkvmerge.0.remove(k);
        assert!(!exact_recipe(&bad));
    }
    checked(src.check());
    assert_eq!(source_bytes, fixture::bytes(&src.file));
    println!(
        "Stale stat and unsupported fixture evidence vetoed: DOVI side data, mastering, missing transfer, region, flag, track identity, auxiliary trees."
    );
}
