//! Advisory metadata differences keyed by segment-local `TrackUID`. No selectors or I/O.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use super::model::{
    Advice, Blocker, BlockerCode, Decision, EvidenceState, Inventory, LanguageReport, LibraryKind,
    Mapping, PolicyReport, PolicyResult, Role, Stream, Track, TrackKind, TrackLanguage, TrackUid,
};

type Rows<'a> = BTreeMap<TrackUid, (&'a Track, &'a Stream, &'a TrackLanguage)>;

fn blocker(code: BlockerCode, field: &str) -> Blocker {
    Blocker {
        code,
        uid: None,
        field: field.into(),
    }
}

/// Validate the join, not the matching algorithm. UIDs, local IDs, stream bindings
/// and type-specific addresses cannot alias; never select a stream by ordinal.
fn checked_rows<'a>(inv: &'a Inventory, report: &'a LanguageReport) -> Result<Rows<'a>, Blocker> {
    if inv.source != report.source {
        return Err(blocker(BlockerCode::SourceMismatch, "languages.source"));
    }
    let mut blockers = Vec::new();
    let view = super::bindings::Bindings::new(inv, &mut blockers);
    if let Some(b) = blockers.into_iter().next() {
        return Err(b);
    }
    let mut type_addresses = BTreeSet::new();
    let mut rows = BTreeMap::new();
    for (uid, stream) in view.streams {
        let track = &inv.tracks[view.tracks[&uid].expect("unique binding")];
        let error = || blocker(BlockerCode::UnprovenMapping, "tracks.mapping");
        let Mapping::Unique { type_index, .. } = track.mapping else {
            return Err(error());
        };
        let kind = stream
            .ffprobe
            .0
            .get("codec_type")
            .and_then(Value::as_str)
            .ok_or_else(error)?;
        if !type_addresses.insert((kind, type_index)) {
            return Err(error());
        }
        if matches!(track.kind, TrackKind::Audio | TrackKind::Subtitle) {
            let lang = report
                .by_uid
                .get(&uid)
                .ok_or_else(|| blocker(BlockerCode::MissingEvidence, "languages.by_uid"))?;
            // Guard against joining a stale report with the right source and UID
            // set but different declarations. Never fill a tag that already exists.
            let p = props(track);
            for (key, reported) in [("language", &lang.iso639), ("language_ietf", &lang.ietf)] {
                if p.get(key).map(Value::as_str) != reported.as_deref().map(Some) {
                    return Err(blocker(
                        BlockerCode::Conflict,
                        "languages.by_uid.declarations",
                    ));
                }
            }
            let mut probe_lang = probe_tags(stream, "language");
            if probe_lang.next().map(Value::as_str) != lang.probe_language.as_deref().map(Some)
                || probe_lang.next().is_some()
            {
                return Err(blocker(
                    BlockerCode::Conflict,
                    "languages.by_uid.probe_language",
                ));
            }
            rows.insert(uid, (track, stream, lang));
        }
    }
    if rows.len() != report.by_uid.len() {
        return Err(blocker(BlockerCode::InvalidIdentity, "languages.by_uid"));
    }
    Ok(rows)
}

fn review(reason: &str) -> Decision {
    Decision {
        advice: Advice::Review,
        reasons: vec![reason.into()],
    }
}

fn props(track: &Track) -> &Value {
    track.mkvmerge.0.get("properties").unwrap_or(&Value::Null)
}

// A null or malformed reported name isn't an empty slot. Look at *both* tools;
// don't overwrite unstructured titles (editions, fansubs, accessibility notes).
fn titles<'a>(track: &'a Track, stream: &'a Stream) -> impl Iterator<Item = &'a Value> {
    props(track)
        .get("track_name")
        .into_iter()
        .chain(probe_tags(stream, "title"))
}

fn probe_tags<'a>(stream: &'a Stream, key: &'static str) -> impl Iterator<Item = &'a Value> {
    stream
        .ffprobe
        .0
        .get("tags")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(move |(k, v)| k.eq_ignore_ascii_case(key).then_some(v))
}

// Explicit opt-in, not the complement of the retained set. Only exact, bare
// MKV IETF declarations qualify: no second ISO normalizer, inferred variants,
// or reconsideration of a language conflict resolved by the language lane.
fn outside(base: &str, lang: &TrackLanguage, library: LibraryKind) -> bool {
    const OTHER: &[&str] = &[
        "pt", "fr", "zh", "de", "it", "cs", "da", "el", "fi", "hu", "ko", "nl", "no", "pl", "ro",
        "sv", "tr",
    ];
    (OTHER.contains(&base) || (base == "ja" && library != LibraryKind::Anime))
        && lang
            .ietf
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case(base))
        && lang.region.is_none()
}

fn label(lang: &TrackLanguage) -> Option<(&'static str, &'static str)> {
    Some(match lang.language.as_deref()? {
        "en" => ("Inglés", "eng"),
        "ja" => ("Japonés", "jpn"),
        "es" => (
            match lang.region.as_deref()? {
                "ES" => "Español",
                "419" | "AR" | "BO" | "CL" | "CO" | "CR" | "CU" | "DO" | "EC" | "GT" | "HN"
                | "MX" | "NI" | "PA" | "PE" | "PR" | "PY" | "SV" | "UY" | "VE" => "Español Latino",
                _ => return None,
            },
            "spa",
        ),
        _ => return None,
    })
}

fn audio_name(label: &str, stream: &Stream) -> Option<String> {
    let ff = &stream.ffprobe.0;
    let codec = match ff.get("codec_name")?.as_str()? {
        "aac" => "AAC",
        "ac3" => "AC-3",
        "eac3" => "E-AC-3",
        "truehd" => "TrueHD",
        "flac" => "FLAC",
        "dts" => "DTS",
        "opus" => "Opus",
        "vorbis" => "Vorbis",
        "mp3" => "MP3",
        _ => return None,
    };
    // Match a reported layout AND count. Never derive LFE, profiles or objects.
    let layout = match (
        ff.get("channel_layout")?.as_str()?,
        ff.get("channels")?.as_u64()?,
    ) {
        ("mono", 1) => "1.0",
        ("stereo", 2) => "2.0",
        ("5.1" | "5.1(side)", 6) => "5.1",
        ("7.1", 8) => "7.1",
        _ => return None,
    };
    Some(format!("{label} ({codec} {layout})"))
}

// After the role/metadata veto, require *positive* evidence for an ordinary,
// enabled text subtitle. A missing protective MKV flag is NOT false.
fn ordinary(track: &Track, stream: &Stream, allow_default: bool) -> bool {
    let p = props(track);
    let ff = &stream.ffprobe.0;
    let Some(default) = p["default_track"].as_bool() else {
        return false;
    };
    let Some(d) = ff.get("disposition").and_then(Value::as_object) else {
        return false;
    };
    p["codec_id"] == "S_TEXT/UTF8"
        && ff.get("codec_name").and_then(Value::as_str) == Some("subrip")
        && p["enabled_track"].as_bool() == Some(true)
        && (allow_default || !default)
        && d.get("default").and_then(Value::as_u64) == Some(u64::from(default))
        && [
            "forced_track",
            "flag_hearing_impaired",
            "flag_visual_impaired",
            "flag_text_descriptions",
            "flag_commentary",
            "flag_original",
        ]
        .iter()
        .all(|k| p[*k].as_bool() == Some(false))
        // These protections don't require the forced/hearing-impaired MKV flags.
        && ["captions", "lyrics", "karaoke"].iter().all(|k| d.get(*k).and_then(Value::as_u64) == Some(0))
}

fn protected_metadata(track: &Track, stream: &Stream) -> bool {
    let p = props(track);
    p.get("enabled_track")
        .is_some_and(|v| v.as_bool() != Some(true))
        || p.as_object().is_some_and(|o| {
            o.iter().any(|(k, v)| {
                (k == "forced_track" || k.starts_with("flag_")) && v.as_bool() != Some(false)
            })
        })
        || stream.ffprobe.0.get("disposition").is_some_and(|v| {
            v.as_object().is_none_or(|o| {
                o.iter()
                    .any(|(k, v)| k != "default" && v.as_u64() != Some(0))
            })
        })
}

fn plain_title(name: &Value) -> bool {
    name.as_str()
        .is_some_and(|s| s.is_empty() || s.eq_ignore_ascii_case("full"))
}

// Use a regional display label only for a simple tag explicitly observed on
// one of the matched rows, not for a title-only hint or a private extension.
fn region_supported(lang: &TrackLanguage, base: &str) -> bool {
    let Some(region) = &lang.region else {
        return lang.title_regions.is_empty();
    };
    let expected = format!("{base}-{region}");
    [&lang.ietf, &lang.probe_language]
        .into_iter()
        .flatten()
        .any(|tag| tag.eq_ignore_ascii_case(&expected))
}

#[derive(Default)]
struct Exclusions {
    candidates: Vec<TrackUid>,
    anchors: Vec<TrackUid>,
}

fn decide(
    uid: TrackUid,
    track: &Track,
    stream: &Stream,
    lang: &TrackLanguage,
    library: LibraryKind,
    ex: &mut Exclusions,
) -> Decision {
    match lang.state {
        EvidenceState::Conflict => return review("language_conflict"),
        EvidenceState::Uncertain => return review("uncertain_language"),
        EvidenceState::Consistent => (),
    }
    let Some(base) = lang.language.as_deref() else {
        return review("uncertain_language");
    };
    // Title hints never qualify a language for an exclusion or a retag.
    if lang.iso639.is_none() && lang.ietf.is_none()
        || matches!(base, "und" | "mul" | "mis" | "zxx" | "")
    {
        return review("undeclared_language");
    }
    if protected_metadata(track, stream)
        || lang
            .title_roles
            .iter()
            .chain(&lang.flag_roles)
            .any(|role| *role != Role::Full)
    {
        return review("protected_role");
    }
    let subtitle = track.kind == TrackKind::Subtitle;
    if subtitle && outside(base, lang, library) {
        if ordinary(track, stream, false)
            && titles(track, stream).all(plain_title)
            && lang.title_regions.is_empty()
        {
            ex.candidates.push(uid);
            return review("no_unique_retained_subtitle");
        }
        return review("subtitle_not_proven_ordinary");
    }
    if subtitle && base == "ja" && library != LibraryKind::Anime {
        return review("unclassified_language_or_region");
    }
    let Some((display, iso)) = label(lang) else {
        return if subtitle || base == "es" {
            review("unclassified_language_or_region")
        } else {
            Decision {
                advice: Advice::Keep {
                    name: None,
                    language: None,
                    language_ietf: None,
                },
                reasons: vec!["preserve_audio".into()],
            }
        };
    };
    // Don't turn unspecified ISO or title-only region hints into verified tags.
    if lang
        .iso639
        .as_deref()
        .is_some_and(|s| !s.eq_ignore_ascii_case(iso))
    {
        return review("unverified_language_tag");
    }
    if !region_supported(lang, base) {
        return review("unverified_region");
    }
    let target = if subtitle {
        display.into()
    } else if let Some(name) = audio_name(display, stream) {
        name
    } else {
        return review("audio_details_unverified");
    };
    if titles(track, stream).any(|v| !plain_title(v) && v.as_str() != Some(&target)) {
        return review("existing_title");
    }
    // An anchor must be a positively identified full subtitle (not merely one
    // without forced/SDH labels). Recheck its final decision after name collisions.
    if subtitle && ordinary(track, stream, true) && lang.title_roles.contains(&Role::Full) {
        ex.anchors.push(uid);
    }
    let name = titles(track, stream)
        .all(|v| v.as_str() == Some(""))
        .then_some(target);
    // Fill absent tags only; never shorten en-GB/es-MX or promote a regional hint.
    let ietf = lang.ietf.is_none()
        && lang.region.is_none()
        && !lang
            .probe_language
            .as_deref()
            .is_some_and(|s| s.contains('-'));
    Decision {
        advice: Advice::Keep {
            name,
            language: lang.iso639.is_none().then(|| iso.into()),
            language_ietf: ietf.then(|| base.into()),
        },
        reasons: vec![
            if !subtitle {
                "preserve_audio"
            } else if display == "Español Latino" {
                "regional_fallback"
            } else {
                "retained_subtitle"
            }
            .into(),
        ],
    }
}

fn name_key(s: &str) -> String {
    s.trim().to_lowercase()
}

fn avoid_collisions(inv: &Inventory, decisions: &mut BTreeMap<TrackUid, Decision>) {
    // Include incumbents even on a reviewed track or auxiliary stream. No UID
    // suffixes and no assumption that another proposal will free up a name.
    let existing: BTreeSet<_> = inv
        .tracks
        .iter()
        .filter_map(|t| props(t).get("track_name"))
        .chain(inv.streams.iter().flat_map(|s| probe_tags(s, "title")))
        .filter_map(Value::as_str)
        .map(name_key)
        .collect();
    let mut proposed = BTreeSet::new();
    let mut collisions = existing;
    for d in decisions.values() {
        if let Advice::Keep { name: Some(n), .. } = &d.advice {
            let key = name_key(n);
            if !proposed.insert(key.clone()) {
                collisions.insert(key);
            }
        }
    }
    for d in decisions.values_mut() {
        if matches!(&d.advice, Advice::Keep { name: Some(n), .. } if collisions.contains(&name_key(n)))
        {
            *d = review("name_collision");
        }
    }
}

/// Consult the language report produced for this inventory in this query.
/// No decision, including `ProposeExclusion`, applies a change to the input.
#[must_use]
pub fn advise(
    inventory: &Inventory,
    languages: &LanguageReport,
    library: LibraryKind,
) -> PolicyReport {
    let result = if !inventory.blockers.is_empty() || !languages.blockers.is_empty() {
        let mut blockers = inventory.blockers.clone();
        blockers.extend_from_slice(
            languages
                .blockers
                .strip_prefix(&inventory.blockers[..])
                .unwrap_or(&languages.blockers),
        );
        PolicyResult::Blocked { blockers }
    } else {
        match checked_rows(inventory, languages) {
            Err(b) => PolicyResult::Blocked { blockers: vec![b] },
            Ok(rows) => {
                let mut ex = Exclusions::default();
                let mut by_uid = rows
                    .into_iter()
                    .map(|(uid, (track, stream, lang))| {
                        (uid, decide(uid, track, stream, lang, library, &mut ex))
                    })
                    .collect();
                avoid_collisions(inventory, &mut by_uid);
                ex.anchors
                    .retain(|uid| matches!(by_uid[uid].advice, Advice::Keep { .. }));
                if let [anchor_uid] = ex.anchors.as_slice() {
                    for uid in ex.candidates {
                        by_uid.insert(
                            uid,
                            Decision {
                                advice: Advice::ProposeExclusion {
                                    anchor_uid: *anchor_uid,
                                },
                                reasons: vec!["outside_language_policy".into()],
                            },
                        );
                    }
                }
                PolicyResult::Advisory { by_uid }
            }
        }
    };
    PolicyReport {
        source: inventory.source.clone(),
        library,
        result,
    }
}

#[cfg(test)]
mod tests {
    use super::super::model::{Metadata, SourceIdentity};
    use super::*;
    use serde_json::json;
    use std::num::NonZeroU64;

    const LIBRARIES: [LibraryKind; 3] = [LibraryKind::Movie, LibraryKind::Tv, LibraryKind::Anime];
    fn uid(n: u64) -> TrackUid {
        TrackUid(NonZeroU64::new(n).unwrap())
    }
    fn object(v: Value) -> Metadata {
        let Value::Object(map) = v else {
            panic!("expected a fixture object")
        };
        Metadata(map)
    }
    fn fixture() -> Inventory {
        Inventory {
            source: SourceIdentity {
                device: 1,
                inode: 2,
                size: 3,
                mtime_ns: 4,
                ctime_ns: 5,
            },
            tracks: vec![],
            streams: vec![],
            mkvmerge: Metadata::default(),
            ffprobe: Metadata::default(),
            blockers: vec![],
        }
    }
    // The four ID spaces deliberately differ, and array positions aren't selectors.
    fn add(
        inv: &mut Inventory,
        id: u64,
        audio: bool,
        iso: Option<&str>,
        ietf: Option<&str>,
        title: Option<&str>,
    ) {
        let kind = if audio {
            TrackKind::Audio
        } else {
            TrackKind::Subtitle
        };
        let n = u32::try_from(inv.tracks.len()).unwrap();
        let ordinal = u32::try_from(inv.streams.iter().filter(|s| s.kind == kind).count()).unwrap();
        let mut p = json!({
            "uid": id, "codec_id": if audio { "A_AAC" } else { "S_TEXT/UTF8" },
            "enabled_track": true, "default_track": false, "forced_track": false,
            "flag_commentary": false, "flag_hearing_impaired": false, "flag_visual_impaired": false,
            "flag_original": false, "flag_text_descriptions": false
        });
        for (k, v) in [
            ("language", iso),
            ("language_ietf", ietf),
            ("track_name", title),
        ] {
            if let Some(v) = v {
                p[k] = json!(v);
            }
        }
        inv.tracks.push(Track {
            uid: Some(uid(id)),
            mkvmerge_id: Some(10 + n),
            kind,
            mapping: Mapping::Unique {
                global_index: 20 + n,
                type_index: ordinal,
            },
            mkvmerge: object(json!({"id":10+n,"properties":p})),
        });
        let mut ff = json!({
            "index": 20+n, "codec_type": if audio { "audio" } else { "subtitle" },
            "codec_name": if audio { "aac" } else { "subrip" }, "tags": {},
            "disposition": { "default": 0, "forced": 0, "comment": 0, "captions": 0, "lyrics": 0,
                "karaoke": 0, "hearing_impaired": 0, "original": 0, "visual_impaired": 0, "descriptions": 0 }
        });
        if audio {
            ff["channels"] = json!(6);
            ff["channel_layout"] = json!("5.1(side)");
        }
        if let Some(v) = iso {
            ff["tags"]["language"] = json!(v);
        }
        if let Some(v) = title {
            ff["tags"]["title"] = json!(v);
        }
        inv.streams.push(Stream {
            global_index: Some(20 + n),
            kind,
            ffprobe: object(ff),
        });
    }
    fn short_pair() -> Inventory {
        let mut inv = fixture();
        add(
            &mut inv,
            u64::MAX,
            false,
            Some("eng"),
            Some("en-GB"),
            Some("Full"),
        );
        add(&mut inv, 39, false, Some("fra"), Some("fr"), None);
        inv
    }
    use crate::media::languages::analyze_languages as report;
    fn decisions(
        inv: &Inventory,
        r: &LanguageReport,
        lib: LibraryKind,
    ) -> BTreeMap<TrackUid, Decision> {
        let PolicyResult::Advisory { by_uid } = advise(inv, r, lib).result else {
            panic!("expected a complete advisory result")
        };
        by_uid
    }
    fn blocked(inv: &Inventory, r: &LanguageReport) {
        assert!(
            matches!(advise(inv,r,LibraryKind::Movie).result, PolicyResult::Blocked {blockers} if !blockers.is_empty())
        );
    }
    #[test]
    fn no_partial_plan_for_blockers_source_or_uid_coverage() {
        let inv = short_pair();
        let r = report(&inv);
        for side in 0..5 {
            let (mut inv, mut r) = (inv.clone(), r.clone());
            match side {
                0 => inv
                    .blockers
                    .push(blocker(BlockerCode::MissingEvidence, "chapters")),
                1 => r.blockers.push(blocker(BlockerCode::Conflict, "streams")),
                2 => r.source.ctime_ns += 1,
                3 => {
                    r.by_uid.remove(&uid(39));
                }
                _ => {
                    let row = r.by_uid[&uid(39)].clone();
                    r.by_uid.insert(uid(545), row);
                }
            }
            blocked(&inv, &r);
        }
        let mut swapped = r.clone();
        swapped
            .by_uid
            .insert(uid(u64::MAX), r.by_uid[&uid(39)].clone());
        blocked(&inv, &swapped);
    }
    #[test]
    fn no_partial_plan_for_aliased_missing_or_misaddressed_rows() {
        let base = short_pair();
        let r = report(&base);
        for case in 0..12 {
            let mut inv = base.clone();
            match case {
                0 => inv.tracks[0].uid = inv.tracks[1].uid,
                1 => inv.tracks[1].uid = None,
                2 => inv.tracks[1].mkvmerge_id = inv.tracks[0].mkvmerge_id,
                3 => inv.tracks[0].mkvmerge_id = None,
                4 => inv.streams[0].global_index = None,
                5 => inv.streams[0].global_index = inv.streams[1].global_index,
                6 => {
                    inv.tracks[1].mapping = Mapping::Ambiguous {
                        global_indices: vec![20, 21],
                    }
                }
                7 => inv.tracks[1].mapping = inv.tracks[0].mapping.clone(),
                8 => {
                    inv.tracks[1].mapping = Mapping::Unique {
                        global_index: 21,
                        type_index: 0,
                    }
                }
                9 => inv.streams[0].kind = TrackKind::Audio,
                10 => {
                    inv.streams.pop();
                }
                _ => {
                    inv.tracks.pop();
                }
            }
            blocked(&inv, &r);
        }
    }
    #[test]
    fn identified_auxiliary_rows_do_not_require_language_decisions() {
        let mut inv = short_pair();
        for (i, kind, raw) in [
            (
                0,
                TrackKind::Video,
                json!({"index":0,"codec_type":"video","disposition":{"attached_pic":1}}),
            ),
            (
                1,
                TrackKind::Attachment,
                json!({"index":1,"codec_type":"attachment"}),
            ),
        ] {
            inv.streams.push(Stream {
                global_index: Some(i),
                kind,
                ffprobe: object(raw),
            });
        }
        let r = report(&inv);
        assert_eq!(decisions(&inv, &r, LibraryKind::Movie).len(), 2);
        inv.streams[2].ffprobe.0["disposition"]["attached_pic"] = json!(0);
        blocked(&inv, &r);
    }

    #[test]
    fn proposals_reference_a_retained_full_subtitle_not_an_audio_or_an_array_position() {
        for library in LIBRARIES {
            let mut inv = short_pair();
            add(&mut inv, 11, true, Some("fra"), Some("fr"), None);
            inv.tracks.reverse();
            inv.streams.reverse();
            let ds = decisions(&inv, &report(&inv), library);
            assert_eq!(
                ds[&uid(39)].advice,
                Advice::ProposeExclusion {
                    anchor_uid: uid(u64::MAX)
                }
            );
            assert!(matches!(ds[&uid(u64::MAX)].advice, Advice::Keep { .. }));
            assert!(matches!(ds[&uid(11)].advice, Advice::Keep { .. }));
        }
    }
    #[test]
    fn no_ordinary_unambiguous_anchor_means_review() {
        for case in 0..9 {
            let mut inv = short_pair();
            match case {
                0 => {
                    inv.tracks[0].mkvmerge.0["properties"]["forced_track"] = json!(true);
                }
                1 => {
                    inv.tracks[0].mkvmerge.0["properties"]["enabled_track"] = json!(false);
                }
                2 => {
                    inv.streams[0].ffprobe.0["disposition"]["comment"] = json!(1);
                }
                3 => {
                    inv.tracks[0].mkvmerge.0["properties"]["codec_id"] = json!("S_HDMV/PGS");
                }
                4 => {
                    add(
                        &mut inv,
                        99,
                        false,
                        Some("spa"),
                        Some("es-MX"),
                        Some("Full"),
                    );
                }
                5 => {
                    inv.tracks[0].mkvmerge.0["properties"]["track_name"] = json!("Inglés");
                    inv.streams[0].ffprobe.0["tags"]["title"] = json!("Inglés");
                }
                6 => {
                    inv.tracks[0].mkvmerge.0["properties"]["flag_hearing_impaired"] = Value::Null;
                }
                7 => {
                    inv.tracks[0].mkvmerge.0["properties"]
                        .as_object_mut()
                        .unwrap()
                        .remove("flag_text_descriptions");
                }
                _ => {
                    inv.streams[0].ffprobe.0["tags"]["title"] = json!("unstructured edition");
                }
            }
            let ds = decisions(&inv, &report(&inv), LibraryKind::Anime);
            assert_eq!(ds[&uid(39)].advice, Advice::Review, "case {case}");
        }
        let mut inv = fixture();
        add(&mut inv, 13, true, Some("eng"), Some("en"), Some("Full"));
        add(&mut inv, 39, false, Some("fra"), Some("fr"), None);
        assert_eq!(
            decisions(&inv, &report(&inv), LibraryKind::Movie)[&uid(39)].advice,
            Advice::Review
        );
    }
    #[test]
    fn protected_unknown_or_malformed_subtitles_never_qualify() {
        let base = short_pair();
        for (k, v) in [
            ("forced_track", json!(true)),
            ("flag_hearing_impaired", json!(true)),
            ("flag_visual_impaired", json!(true)),
            ("default_track", json!(true)),
            ("flag_original", json!(true)),
            ("flag_commentary", Value::Null),
            ("flag_future", json!(true)),
            ("enabled_track", json!(0)),
            ("codec_id", json!("S_TEXT/ASS")),
            ("codec_id", json!("S_HDMV/PGS")),
            ("track_name", json!("Dubtitles")),
        ] {
            let mut inv = base.clone();
            inv.tracks[1].mkvmerge.0["properties"][k] = v;
            assert_eq!(
                decisions(&inv, &report(&inv), LibraryKind::Tv)[&uid(39)].advice,
                Advice::Review,
                "{k}"
            );
        }
        for key in [
            "forced_track",
            "flag_hearing_impaired",
            "flag_visual_impaired",
            "flag_original",
            "flag_commentary",
            "flag_text_descriptions",
            "enabled_track",
            "default_track",
        ] {
            let mut inv = base.clone();
            inv.tracks[1].mkvmerge.0["properties"]
                .as_object_mut()
                .unwrap()
                .remove(key);
            assert_eq!(
                decisions(&inv, &report(&inv), LibraryKind::Tv)[&uid(39)].advice,
                Advice::Review,
                "{key}"
            );
        }
        for v in [Value::Null, json!(1), json!(false)] {
            let mut inv = base.clone();
            inv.streams[1].ffprobe.0["disposition"]["captions"] = v;
            assert_eq!(
                decisions(&inv, &report(&inv), LibraryKind::Movie)[&uid(39)].advice,
                Advice::Review
            );
        }
        for role in [
            Role::Forced,
            Role::Sdh,
            Role::ClosedCaptions,
            Role::Commentary,
            Role::SignsSongs,
            Role::Descriptive,
            Role::Original,
        ] {
            for from_title in [true, false] {
                let mut r = report(&base);
                let row = r.by_uid.get_mut(&uid(39)).unwrap();
                if from_title {
                    row.title_roles.push(role);
                } else {
                    row.flag_roles.push(role);
                }
                assert_eq!(
                    decisions(&base, &r, LibraryKind::Tv)[&uid(39)].advice,
                    Advice::Review
                );
            }
        }
    }
    #[test]
    fn regional_fallbacks_anime_and_undeclared_languages() {
        let mut inv = short_pair();
        add(&mut inv, 1, false, Some("jpn"), Some("ja"), None);
        add(&mut inv, 2, false, Some("spa"), Some("es-MX"), None);
        add(&mut inv, 3, false, Some("spa"), None, None);
        add(&mut inv, 4, false, None, None, None);
        add(&mut inv, 5, false, Some("fra"), Some("fr-x-fansub"), None);
        add(&mut inv, 6, false, Some("fra"), None, None);
        let mut r = report(&inv);
        r.by_uid
            .get_mut(&uid(3))
            .unwrap()
            .title_regions
            .push("ES".into());
        r.by_uid.get_mut(&uid(4)).unwrap().language = Some("fr".into());
        for lib in LIBRARIES {
            let ds = decisions(&inv, &r, lib);
            assert_eq!(
                matches!(ds[&uid(1)].advice, Advice::ProposeExclusion { .. }),
                lib != LibraryKind::Anime
            );
            assert!(matches!(
                ds[&uid(2)].advice,
                Advice::Keep {
                    language_ietf: None,
                    ..
                }
            ));
            for id in [3, 4, 5, 6] {
                assert_eq!(ds[&uid(id)].advice, Advice::Review);
            }
        }
    }
    #[test]
    fn existing_or_competing_titles_veto_all_suggestions_for_colliding_rows() {
        let mut inv = fixture();
        add(&mut inv, 1, false, None, Some("en-US"), None);
        add(&mut inv, 2, false, None, Some("en-GB"), None);
        let ds = decisions(&inv, &report(&inv), LibraryKind::Movie);
        for id in [1, 2] {
            assert_eq!(ds[&uid(id)], review("name_collision"));
        }
        inv.streams[1].ffprobe.0["tags"]["TITLE"] = json!("  INGLÉS ");
        let mut r = report(&inv);
        r.by_uid.get_mut(&uid(2)).unwrap().state = EvidenceState::Conflict;
        let ds = decisions(&inv, &r, LibraryKind::Movie);
        assert_eq!(ds[&uid(1)], review("name_collision"));
        assert_eq!(ds[&uid(2)].advice, Advice::Review);
    }
    #[test]
    fn unresolved_readings_dominate_even_with_an_anchor_and_complete_flags() {
        let mut inv = short_pair();
        add(&mut inv, 1, true, Some("eng"), Some("en"), None);
        for state in [EvidenceState::Conflict, EvidenceState::Uncertain] {
            let mut r = report(&inv);
            for row in r.by_uid.values_mut() {
                row.state = state;
            }
            assert!(
                decisions(&inv, &r, LibraryKind::Movie)
                    .values()
                    .all(|d| d.advice == Advice::Review)
            );
        }
    }
    #[test]
    fn neither_layout_nor_atmos_can_be_inferred_from_channels_codec_or_title() {
        let mut inv = fixture();
        add(&mut inv, 1, true, Some("eng"), None, None);
        inv.streams[0]
            .ffprobe
            .0
            .insert("codec_name".into(), json!("truehd"));
        for layout in [Value::Null, json!("stereo"), json!("unknown")] {
            inv.streams[0]
                .ffprobe
                .0
                .insert("channel_layout".into(), layout);
            assert_eq!(
                decisions(&inv, &report(&inv), LibraryKind::Anime)[&uid(1)].advice,
                Advice::Review
            );
        }
        inv.streams[0]
            .ffprobe
            .0
            .insert("channel_layout".into(), json!("5.1"));
        assert!(
            matches!(&decisions(&inv,&report(&inv),LibraryKind::Anime)[&uid(1)].advice,Advice::Keep{name:Some(n),..} if n=="Inglés (TrueHD 5.1)")
        );
        inv.tracks[0].mkvmerge.0["properties"]["track_name"] = json!("English Atmos 7.1");
        assert_eq!(
            decisions(&inv, &report(&inv), LibraryKind::Movie)[&uid(1)].advice,
            Advice::Review
        );
    }
    #[test]
    fn applying_only_keep_differences_in_memory_by_uid_reaches_a_fixed_point() {
        let mut inv = fixture();
        add(&mut inv, u64::MAX, true, Some("eng"), None, None);
        add(&mut inv, 567, false, None, Some("es-MX"), None);
        add(&mut inv, 55, false, Some("eng"), Some("en-GB"), None);
        inv.tracks.reverse();
        let before = inv.clone();
        let ds = decisions(&inv, &report(&inv), LibraryKind::Movie);
        assert_eq!(inv, before);
        assert!(
            matches!(&ds[&uid(u64::MAX)].advice,Advice::Keep{name:Some(n),language:None,language_ietf:Some(t)} if n=="Inglés (AAC 5.1)" && t=="en")
        );
        assert!(
            matches!(&ds[&uid(567)].advice,Advice::Keep{name:Some(n),language:Some(iso),language_ietf:None} if n=="Español Latino" && iso=="spa")
        );
        for track in &mut inv.tracks {
            let Advice::Keep {
                name,
                language,
                language_ietf,
            } = &ds[&track.uid.unwrap()].advice
            else {
                panic!("fixture should have no vetoes")
            };
            let Mapping::Unique { global_index, .. } = track.mapping else {
                unreachable!()
            };
            let stream = inv
                .streams
                .iter_mut()
                .find(|s| s.global_index == Some(global_index))
                .unwrap();
            for (key, value) in [
                ("track_name", name),
                ("language", language),
                ("language_ietf", language_ietf),
            ] {
                if let Some(v) = value {
                    track.mkvmerge.0["properties"][key] = json!(v);
                    match key {
                        "track_name" => stream.ffprobe.0["tags"]["title"] = json!(v),
                        "language" => stream.ffprobe.0["tags"]["language"] = json!(v),
                        _ => (),
                    }
                }
            }
        }
        assert!(
            decisions(&inv, &report(&inv), LibraryKind::Movie)
                .values()
                .all(|d| matches!(
                    d.advice,
                    Advice::Keep {
                        name: None,
                        language: None,
                        language_ietf: None
                    }
                ))
        );
    }
}
