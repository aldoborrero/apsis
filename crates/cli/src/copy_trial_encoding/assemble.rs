//! Alternate fixture-only assay: transform one stream, then pass mkvmerge two
//! distinct read-only inputs. Never supply or restore a UID on either input.
use super::*;
use apsis_engine::media::model::Stream;
use serde_json::Value;

struct VideoStage {
    file: File,
    id: SourceIdentity,
    origin: SourceIdentity,
}

// Closed recipe: optional AV dispositions are not a license to process a new
// role. Compare *all* reported bits, and require the core ones to exist.
fn fixture_roles(s: &Stream, video: bool) -> bool {
    let Some(bits) = s.ffprobe.0.get("disposition").and_then(Value::as_object) else {
        return false;
    };
    [
        "default",
        "dub",
        "original",
        "forced",
        "comment",
        "hearing_impaired",
        "visual_impaired",
        "descriptions",
        "attached_pic",
    ]
    .iter()
    .all(|k| bits.contains_key(*k))
        && bits.iter().all(|(k, v)| match (k.as_str(), v.as_u64()) {
            (_, Some(0)) | ("default", Some(1)) => true,
            ("dub", Some(1)) => video,
            _ => false,
        })
}

fn original_roles(inv: &Inventory) -> bool {
    exact_recipe(inv)
        && fixture_roles(&inv.streams[0], true)
        && fixture_roles(&inv.streams[1], false)
}

fn transformed_uid(mid: &Inventory, source: &Inventory) -> Option<TrackUid> {
    let ([track], [stream]) = (mid.tracks.as_slice(), mid.streams.as_slice()) else {
        return None;
    };
    let uid = track.uid?;
    let p = track.mkvmerge.0.get("properties")?;
    let v = &source.streams.first()?.ffprobe.0;
    let f = &stream.ffprobe.0;
    (mid.blockers.is_empty()
        && uid != VIDEO
        && uid != AUDIO
        && track.kind == TrackKind::Video
        && stream.kind == track.kind
        && track.mapping
            == (Mapping::Unique {
                global_index: 0,
                type_index: 0,
            })
        && stream.global_index == Some(0)
        && p["codec_id"] == "V_AV1"
        && f.get("codec_name").and_then(Value::as_str) == Some("av1")
        && fixture_roles(stream, true)
        && p["enabled_track"] == true
        && p["forced_track"] == false
        && p.as_object().is_some_and(|p| {
            p.iter()
                .all(|(k, v)| !k.starts_with("flag_") || v.as_bool() == Some(false))
        })
        && !f.contains_key("side_data_list")
        && ["width", "height", "time_base", "pix_fmt", "color_transfer"]
            .iter()
            .all(|k| v.get(*k).is_some_and(|x| Some(x) == f.get(*k)))
        && ["attachments", "chapters"].iter().all(|k| {
            mid.mkvmerge
                .0
                .get(*k)
                .and_then(Value::as_array)
                .is_some_and(Vec::is_empty)
        }))
    .then_some(uid)
}

impl VideoStage {
    async fn encode(src: &fixture::Pin<'_>, before: &Inventory) -> Result<Self, Error> {
        if !original_roles(before) {
            return Err(Error::Input);
        }
        let file = encode_streams(src, before, Streams::VideoOnly).await?;
        let id = identity(&file.metadata().map_err(|_| Error::Internal)?);
        Ok(Self {
            file,
            id,
            origin: src.source.clone(),
        })
    }
    fn check(&self, src: &fixture::Pin<'_>) -> Result<(), Error> {
        src.check()?;
        let m = self.file.metadata().map_err(|_| Error::SourceChanged)?;
        if self.origin != src.source || !m.is_file() || m.nlink() != 0 || identity(&m) != self.id {
            return Err(Error::SourceChanged);
        }
        Ok(())
    }
    async fn assemble(
        &self,
        src: &fixture::Pin<'_>,
        before: &Inventory,
    ) -> Result<(File, Inventory), Error> {
        self.check(src)?;
        // Fresh captured roles and UID mapping before the second child. A stale
        // pin, changed manifest, second video or a UID collision closes the lane.
        let original = src.observe().await?;
        if &original != before || !original_roles(&original) {
            return Err(Error::SourceChanged);
        }
        let mid = inspect_pinned(&self.file, &self.id, || self.check(src)).await?;
        transformed_uid(&mid, &original).ok_or(Error::Input)?;
        if witness::video(&src.file).await? != witness::video(&self.file).await? {
            return Err(Error::MediaFailed);
        }
        let out = scratch()?;
        let mut c = limited(Tool::Muxer.path()?)?;
        c.args(["--quiet", "--disable-track-statistics-tags", "--output"])
            .arg(parent_fd(&out))
            // No audio can come from the encoder: its result was corroborated as
            // video only. Audio comes directly from the original read-only FD.
            .arg("--no-audio")
            .arg(parent_fd(&self.file))
            .args(["--no-video", "/proc/self/fd/0"])
            .stdin(src.file.try_clone().map_err(|_| Error::Internal)?);
        self.check(src)?;
        let result = silent(c).await;
        self.check(src)?;
        result?;
        let file = finish_output(out, &self.origin)?;
        let m = file.metadata().map_err(|_| Error::Internal)?;
        if (m.dev(), m.ino()) == (self.id.device, self.id.inode) {
            return Err(Error::Internal);
        }
        Ok((file, mid))
    }
}

/// Only closed labels from the fixture, never raw metadata or generated UIDs.
fn report_changes(original: &Inventory, final_inv: &Inventory, diff: &ManifestDiff) {
    let p = &original.tracks[0].mkvmerge.0["properties"];
    let q = &final_inv.tracks[0].mkvmerge.0["properties"];
    let video_fields: Vec<_> = [
        "language",
        "language_ietf",
        "forced_track",
        "default_track",
        "enabled_track",
        "flag_original",
        "flag_commentary",
        "flag_visual_impaired",
        "flag_hearing_impaired",
        "flag_text_descriptions",
        "pixel_dimensions",
        "color_range",
        "color_transfer_characteristics",
    ]
    .into_iter()
    .filter(|k| p.get(*k) != q.get(*k))
    .collect();
    let changed: std::collections::BTreeSet<_> = diff
        .differences
        .iter()
        .filter(|d| d.uid.is_none())
        .map(|d| match d.field.as_str() {
            f @ ("mkvmerge.container.properties.date_local"
            | "mkvmerge.container.properties.date_utc"
            | "mkvmerge.container.properties.duration"
            | "mkvmerge.container.properties.segment_uid"
            | "mkvmerge.container.properties.writing_application"
            | "mkvmerge.container.properties.muxing_application"
            | "ffprobe.format.size"
            | "ffprobe.format.bit_rate"
            | "ffprobe.format.duration"
            | "ffprobe.format.tags.ENCODER"
            | "ffprobe.format.tags.creation_time") => f,
            f if f.starts_with("mkvmerge.track_tags") => "mkvmerge.track_tags",
            f if f.starts_with("mkvmerge.global_tags") => "mkvmerge.global_tags",
            _ => "other_container_field",
        })
        .collect();
    println!(
        "Actual segment/format changes (redacted): {changed:?}; source vs derivative video property changes (selected): {video_fields:?}."
    );
}

fn reject_substitutions(mid: &Inventory, original: &Inventory) {
    let mut substitute = mid.clone();
    for uid in [VIDEO, AUDIO] {
        substitute.tracks[0].uid = Some(uid);
        assert_eq!(transformed_uid(&substitute, original), None);
    }
    substitute = mid.clone();
    substitute.streams[0]
        .ffprobe
        .0
        .get_mut("disposition")
        .unwrap()["comment"] = 1.into();
    assert_eq!(transformed_uid(&substitute, original), None);
    assert_eq!(transformed_uid(original, original), None); // contains audio, not the video-only derivative
}

#[tokio::test]
#[ignore = "private CPU video-only encode and two-FD mkvmerge assay"]
async fn original_audio_and_transformed_video_keep_separate_identities() {
    let policy = compile_policy(CONFIG).unwrap();
    let lib = "x".to_owned().try_into().unwrap();
    let specimen = checked(Specimen::new(Flavor::Ordinary).await);
    let src = checked(specimen.pin());
    let source_bytes = fixture::bytes(&src.file);
    let before = checked(snapshot(&src.file, &src.source, || src.check(), &policy, &lib).await);
    let original = &before.manifest.inventory;
    assert!(original_roles(original));
    assert!(before.plan.report().operation.is_none());
    assert!(
        before
            .plan
            .report()
            .reviews
            .iter()
            .any(|r| r.reason == "ordinary_video_unverified")
    );
    let stage = checked(VideoStage::encode(&src, original).await);
    let mut expired = original.clone();
    expired.source.mtime_ns += 1;
    assert!(matches!(
        stage.assemble(&src, &expired).await,
        Err(Error::SourceChanged)
    ));
    let (out, mid) = checked(stage.assemble(&src, original).await);
    let id = identity(&out.metadata().unwrap());
    let check = || {
        stage.check(&src)?;
        let m = out.metadata().map_err(|_| Error::SourceChanged)?;
        (identity(&m) == id && m.nlink() == 0)
            .then_some(())
            .ok_or(Error::SourceChanged)
    };
    let after = checked(snapshot(&out, &id, check, &policy, &lib).await);
    let final_inv = &after.manifest.inventory;
    let derivative = transformed_uid(&mid, original).unwrap();
    let [v, a] = final_inv.tracks.as_slice() else {
        panic!("expected one new video and one original audio")
    };
    assert_eq!(final_inv.blockers, []);
    assert_eq!((v.uid, a.uid), (Some(derivative), Some(AUDIO)));
    assert_eq!((v.kind, a.kind), (TrackKind::Video, TrackKind::Audio));
    assert_eq!(
        v.mapping,
        Mapping::Unique {
            global_index: 0,
            type_index: 0
        }
    );
    assert_eq!(
        a.mapping,
        Mapping::Unique {
            global_index: 1,
            type_index: 0
        }
    );
    let ap = &a.mkvmerge.0["properties"];
    assert_eq!(ap["language_ietf"], "es-MX");
    assert!(fixture::explicit_bits(ap));
    assert_eq!(
        final_inv.streams[1].ffprobe.0["disposition"],
        original.streams[1].ffprobe.0["disposition"]
    );
    let diff = preservation::compare(&before.manifest, &after.manifest);
    assert!(changed_uid(&diff, VIDEO));
    assert!(diff.differences.iter().all(|d| d.uid != Some(AUDIO)));
    reject_substitutions(&mid, original);
    let controls = checked(witness::compare(&src.file, &out).await);
    assert!(controls.same_audio_packets && controls.same_picture_timeline);
    assert_eq!(output_veto(&diff, &controls), OutputVeto::TrackIdentityLost);
    assert_eq!(before.plan.report().revision, after.plan.report().revision);
    assert_eq!(
        after.plan.report().status,
        apsis_engine::plan::policy::Status::Assessed
    );
    assert_eq!(
        after.plan.report().operation,
        Some(apsis_engine::plan::policy::Operation::Noop)
    );
    assert_eq!(after.plan.report().capability, "unverified");
    report_changes(original, final_inv, &diff);
    assert_eq!(fixture::bytes(&src.file), source_bytes);
    checked(check());
    println!(
        "CPU two-FD assembly: original audio UID, FLAC packets/times, es-MX and flags retained. New AV1 UID carried from intermediate, NOT original VP8 UID; decoded pictures/timing match. Final veto. Replan {:?}/{:?}; audio manifest diffs={}, container diffs={}, generated video lost explicit commentary declaration={}.",
        after.plan.report().status,
        after.plan.report().operation,
        diff.differences
            .iter()
            .filter(|d| d.uid == Some(AUDIO))
            .count(),
        diff.differences.iter().filter(|d| d.uid.is_none()).count(),
        v.mkvmerge.0["properties"].get("flag_commentary").is_none()
    );
}
