//! Advisory metadata differences keyed by segment-local `TrackUID`. No selectors or I/O.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use super::model::{
    Advice, Blocker, BlockerCode, Decision, EvidenceState, Inventory, LanguageReport, LibraryKind,
    Mapping, MetadataSuggestions, PolicyReport, PolicyResult, Role, Stream, Track, TrackKind,
    TrackLanguage, TrackUid,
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
        suggestions: None,
    }
}

pub(crate) fn props(track: &Track) -> &Value {
    track.mkvmerge.0.get("properties").unwrap_or(&Value::Null)
}

// A null or malformed reported name isn't an empty slot. Look at *both* tools;
// don't overwrite unstructured titles (editions, fansubs, accessibility notes).
pub(crate) fn titles<'a>(track: &'a Track, stream: &'a Stream) -> impl Iterator<Item = &'a Value> {
    props(track)
        .get("track_name")
        .into_iter()
        .chain(probe_tags(stream, "title"))
}

pub(crate) fn probe_tags<'a>(
    stream: &'a Stream,
    key: &'static str,
) -> impl Iterator<Item = &'a Value> {
    stream
        .ffprobe
        .0
        .get("tags")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(move |(k, v)| k.eq_ignore_ascii_case(key).then_some(v))
}

// Base-language profile, not the complement of the retained set. Coverage can
// report this fact alone; it never suffices for an exclusion.
pub(super) fn outside_profile(base: &str, library: LibraryKind) -> bool {
    const OTHER: &[&str] = &[
        "pt", "fr", "zh", "de", "it", "cs", "da", "el", "fi", "hu", "ko", "nl", "no", "pl", "ro",
        "sv", "tr",
    ];
    OTHER.contains(&base) || (base == "ja" && library != LibraryKind::Anime)
}

// Only exact, bare MKV IETF declarations qualify for the exclusion lane.
fn outside(base: &str, lang: &TrackLanguage, library: LibraryKind) -> bool {
    outside_profile(base, library)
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

// The first spelling is used for display; the others are whole-title components
// that express the same observed fact. No object audio or DTS profile aliases.
struct AudioFormat {
    codec: &'static [&'static str],
    layout: &'static [&'static str],
}

fn audio_format(stream: &Stream) -> Option<AudioFormat> {
    let ff = &stream.ffprobe.0;
    let codec: &[_] = match ff.get("codec_name")?.as_str()? {
        "aac" => &["AAC"],
        "ac3" => &["AC-3", "AC3", "Dolby Digital", "DD"],
        "eac3" => &[
            "E-AC-3",
            "EAC3",
            "E-AC3",
            "Dolby Digital Plus",
            "DD+",
            "DDP",
        ],
        "truehd" => &["TrueHD", "Dolby TrueHD"],
        "flac" => &["FLAC"],
        "dts" => &["DTS"],
        "opus" => &["Opus"],
        "vorbis" => &["Vorbis"],
        "mp3" => &["MP3"],
        _ => return None,
    };
    // Match a reported layout AND count. Never derive LFE, profiles or objects.
    Some(AudioFormat {
        codec,
        layout: layout_aliases(stream)?,
    })
}

pub(crate) fn layout_aliases(stream: &Stream) -> Option<&'static [&'static str]> {
    let ff = &stream.ffprobe.0;
    Some(
        match (
            ff.get("channel_layout")?.as_str()?,
            ff.get("channels")?.as_u64()?,
        ) {
            ("mono", 1) => &["1.0", "mono"],
            ("stereo", 2) => &["2.0", "stereo"],
            ("5.1" | "5.1(side)", 6) => &["5.1"],
            ("7.1", 8) => &["7.1"],
            _ => return None,
        },
    )
}

fn audio_name(label: &str, stream: &Stream) -> Option<String> {
    let f = audio_format(stream)?;
    Some(format!("{label} ({} {})", f.codec[0], f.layout[0]))
}

/// The advisor vetoes active protections. For *writing*, also require that
/// positive observations rather than merely the absence of a conflict.
pub(crate) fn observed_audio(track: &Track, stream: &Stream) -> bool {
    let Some(p) = track.mkvmerge.0.get("properties") else {
        return false;
    };
    let Some(d) = stream.ffprobe.0.get("disposition") else {
        return false;
    };
    track.kind == TrackKind::Audio
        && p["enabled_track"].as_bool() == Some(true)
        && p["default_track"]
            .as_bool()
            .is_some_and(|v| d["default"].as_u64() == Some(u64::from(v)))
        // MKV FlagOriginal is tri-state: explicit false can signal a dub. Require
        // no such declaration AND neutral `original` and `dub` observations below.
        && p.get("flag_original").is_none()
        && [
            "forced_track",
            "flag_commentary",
            "flag_hearing_impaired",
            "flag_visual_impaired",
            "flag_text_descriptions",
        ]
        .iter()
        .all(|k| p[*k].as_bool() == Some(false))
        && [
            "forced",
            "original",
            "comment",
            "hearing_impaired",
            "visual_impaired",
            "descriptions",
            "dub",
            "karaoke",
            "lyrics",
            "captions",
        ]
        .iter()
        .all(|k| d[*k].as_u64() == Some(0))
}

// After the role/metadata veto, require *positive* evidence for an ordinary,
// enabled text subtitle. A missing protective MKV flag is NOT false.
pub(crate) fn ordinary(track: &Track, stream: &Stream, allow_default: bool) -> bool {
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Protection {
    None,
    ForcedOnly,
    Special,
}

/// Shared by advice and coverage. A forced bit does not cancel other protections;
/// unknown/invalid active metadata is never evidence for an ordinary subtitle.
pub(crate) fn protection(track: &Track, stream: &Stream, lang: &TrackLanguage) -> Protection {
    let roles = || lang.title_roles.iter().chain(&lang.flag_roles);
    let p = props(track);
    let d = stream.ffprobe.0.get("disposition");
    let forced = p["forced_track"].as_bool() == Some(true)
        || d.is_some_and(|v| v["forced"].as_u64() == Some(1))
        || roles().any(|r| *r == Role::Forced);
    let special = p
        .get("enabled_track")
        .is_some_and(|v| v.as_bool() != Some(true))
        || p.get("forced_track").is_some_and(|v| !v.is_boolean())
        || p.as_object().is_some_and(|o| {
            o.iter()
                .any(|(k, v)| k.starts_with("flag_") && v.as_bool() != Some(false))
        })
        || d.is_some_and(|v| {
            v.as_object().is_none_or(|o| {
                o.iter().any(|(k, v)| match k.as_str() {
                    "default" => false,
                    "forced" => !matches!(v.as_u64(), Some(0 | 1)),
                    _ => v.as_u64() != Some(0),
                })
            })
        })
        || roles().any(|r| !matches!(r, Role::Full | Role::Forced));
    if special {
        Protection::Special
    } else if forced {
        Protection::ForcedOnly
    } else {
        Protection::None
    }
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

fn compatible_iso(lang: &TrackLanguage, expected: &str) -> bool {
    lang.iso639
        .as_deref()
        .is_none_or(|s| s.eq_ignore_ascii_case(expected))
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
    if protection(track, stream, lang) != Protection::None {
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
                suggestions: None,
            }
        };
    };
    // Don't turn unspecified ISO or title-only region hints into verified tags.
    if !compatible_iso(lang, iso) {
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
        suggestions: None,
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

// Match the *whole* short title against facts on this UID. A matching word
// buried in an edition/role/profile is not enough. This is a display grammar,
// not a source of language, region, role, codec or layout evidence.
fn technical_title(title: &str, display: &str, stream: &Stream) -> bool {
    if title.len() > 128 {
        return false;
    }
    let language: &[&str] = match display {
        "Inglés" => &["inglés", "ingles", "english", "eng", "en"],
        "Japonés" => &["japonés", "japones", "japanese", "日本語", "jpn", "ja"],
        "Español" => &["español", "espanol", "spanish", "castellano", "spa", "es"],
        "Español Latino" => &[
            "español latino",
            "latino",
            "español",
            "espanol",
            "spanish",
            "spa",
            "es",
        ],
        _ => return false,
    };
    technical_components(title, language, stream)
}

pub(crate) fn technical_components(title: &str, language: &[&str], stream: &Stream) -> bool {
    if title.len() > 128 {
        return false;
    }
    let (codec, layout): (&[&str], &[&str]) = if let Some(f) = audio_format(stream) {
        (f.codec, f.layout)
    } else {
        let codec: &[_] = match stream.ffprobe.0.get("codec_name").and_then(Value::as_str) {
            Some("subrip") => &["subrip", "srt"],
            Some("ass") => &["ass"],
            Some("hdmv_pgs_subtitle") => &["pgs"],
            _ => &[],
        };
        (codec, &[])
    };
    let mut groups = [language, codec, layout];
    let normalized = title.to_lowercase();
    if stream.kind == TrackKind::Audio && normalized.contains(" / ") {
        // Legacy _track_title: three whole fields, one per fact. Don't strip
        // arbitrary slashes or discard a regional qualifier, edition or profile.
        for field in normalized.split(" / ") {
            let Some(group) = groups.iter_mut().find(|aliases| {
                aliases
                    .iter()
                    .any(|alias| field.trim().eq_ignore_ascii_case(alias))
            }) else {
                return false;
            };
            *group = &[];
        }
        return groups.iter().all(|g| g.is_empty());
    }
    let normalized = normalized.replace(['(', ')', '[', ']', '|'], " ");
    let normalized = normalized
        .split_whitespace()
        .filter(|w| *w != "-")
        .collect::<Vec<_>>()
        .join(" ");
    let mut remaining = normalized.as_str();
    while !remaining.is_empty() {
        let mut matched = false;
        for group in &mut groups {
            if let Some(tail) = group.iter().find_map(|s| {
                let (prefix, tail) = remaining.split_at_checked(s.len())?;
                (prefix.eq_ignore_ascii_case(s) && (tail.is_empty() || tail.starts_with(' ')))
                    .then(|| tail.trim_start())
            }) {
                remaining = tail;
                *group = &[];
                matched = true;
                break;
            }
        }
        if !matched {
            return false;
        }
    }
    !normalized.is_empty()
}

fn suggested_name(
    track: &Track,
    stream: &Stream,
    lang: &TrackLanguage,
    display: &str,
) -> Option<String> {
    // Do not turn a title or a flag carrying a role (including Full) into a
    // generic display label. Language fields can still be considered separately.
    if protection(track, stream, lang) != Protection::None
        || !lang.title_roles.is_empty()
        || !lang.flag_roles.is_empty()
    {
        return None;
    }
    let target = if track.kind == TrackKind::Audio {
        audio_name(display, stream)?
    } else {
        display.into()
    };
    let mut observed = None;
    for value in titles(track, stream) {
        let name = value.as_str()?;
        if observed.is_some_and(|s| s != name) {
            return None;
        }
        observed = Some(name);
    }
    let name = observed.unwrap_or_default();
    (name != target && (name.is_empty() || technical_title(name, display, stream)))
        .then_some(target)
}

fn suggestions(
    track: &Track,
    stream: &Stream,
    lang: &TrackLanguage,
    library: LibraryKind,
) -> Option<MetadataSuggestions> {
    let base = lang.language.as_deref()?;
    if lang.state != EvidenceState::Consistent
        || (lang.iso639.is_none() && lang.ietf.is_none())
        || (track.kind == TrackKind::Subtitle && base == "ja" && library != LibraryKind::Anime)
        || !region_supported(lang, base)
    {
        return None;
    }
    let (display, iso) = label(lang)?;
    if !compatible_iso(lang, iso) {
        return None;
    }
    // Only fill missing tags. Never shorten a regional tag, script, variant
    // or extension, including a specific spelling observed only by ffprobe.
    let language_ietf = if lang.ietf.is_some() {
        None
    } else if let Some(region) = &lang.region {
        Some(format!("{base}-{region}")) // region_supported checked the exact tag
    } else if lang
        .probe_language
        .as_deref()
        .is_some_and(|tag| tag.contains('-'))
    {
        None
    } else {
        Some(base.to_owned())
    };
    let s = MetadataSuggestions {
        name: suggested_name(track, stream, lang, display),
        language: lang.iso639.is_none().then(|| iso.into()),
        language_ietf,
    };
    (s != MetadataSuggestions::default()).then_some(s)
}

pub(crate) fn name_key(s: &str) -> String {
    icu_normalizer::ComposingNormalizer::new_nfc()
        .normalize(&s.trim().to_lowercase())
        .into_owned()
}

fn legacy_name(d: &Decision) -> Option<&str> {
    match &d.advice {
        Advice::Keep { name, .. } => name.as_deref(),
        _ => None,
    }
}

fn proposed_name(d: &Decision) -> Option<&str> {
    // Both representations use the same display target for a given UID.
    legacy_name(d).or_else(|| d.suggestions.as_ref()?.name.as_deref())
}

fn avoid_collisions(
    inv: &Inventory,
    rows: &Rows<'_>,
    decisions: &mut BTreeMap<TrackUid, Decision>,
) {
    // Include incumbents even on a reviewed track or auxiliary stream. No UID
    // suffixes and no assumption that another proposal will free up a name.
    let owners: BTreeMap<_, _> = rows
        .iter()
        .map(|(uid, (_, s, _))| (s.global_index, *uid))
        .collect();
    let mut existing = BTreeMap::new();
    // None reserves a name held by multiple UIDs or an unattributed stream.
    let mut reserve = |value: &Value, uid: Option<TrackUid>| {
        if let Some(title) = value.as_str() {
            existing
                .entry(name_key(title))
                .and_modify(|owner| {
                    if *owner != uid {
                        *owner = None;
                    }
                })
                .or_insert(uid);
        }
    };
    for t in &inv.tracks {
        if let Some(name) = props(t).get("track_name") {
            reserve(name, t.uid);
        }
    }
    for s in &inv.streams {
        for name in probe_tags(s, "title") {
            reserve(name, owners.get(&s.global_index).copied());
        }
    }
    // A Review suggestion can veto a name, never change the legacy action
    // or qualify/disqualify an exclusion anchor. Count one target per UID.
    let mut counts = BTreeMap::<_, (usize, usize)>::new();
    for d in decisions.values() {
        if let Some(n) = proposed_name(d) {
            let (all, legacy) = counts.entry(name_key(n)).or_default();
            *all += 1;
            *legacy += usize::from(legacy_name(d).is_some());
        }
    }
    for (uid, d) in decisions {
        let Some(key) = proposed_name(d).map(name_key) else {
            continue;
        };
        let occupied = existing.get(&key).is_some_and(|owner| *owner != Some(*uid));
        let (all, legacy) = counts[&key];
        if legacy_name(d).is_some() && (occupied || legacy > 1) {
            *d = review("name_collision");
            continue;
        }
        let (track, stream, _) = rows[uid];
        // Don't vacate a contested incumbent either: that would enable a new
        // rename on the next pass. Chains of proposals are not reservations.
        let contested_incumbent = titles(track, stream)
            .filter_map(Value::as_str)
            .any(|title| {
                let incumbent = name_key(title);
                counts
                    .get(&incumbent)
                    .is_some_and(|&(n, _)| n > usize::from(incumbent == key))
            });
        if occupied || all > 1 || contested_incumbent {
            if let Advice::Keep { name, .. } = &mut d.advice {
                *name = None;
            }
            if let Some(s) = &mut d.suggestions {
                s.name = None;
                if s.language.is_none() && s.language_ietf.is_none() {
                    d.suggestions = None;
                }
            }
            d.reasons.push("name_collision".into());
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
                    .iter()
                    .map(|(&uid, &(track, stream, lang))| {
                        let mut decision = decide(uid, track, stream, lang, library, &mut ex);
                        decision.suggestions = suggestions(track, stream, lang, library);
                        (uid, decision)
                    })
                    .collect();
                avoid_collisions(inventory, &rows, &mut by_uid);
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
                                suggestions: None,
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
    fn incumbent_comparison_uses_uid_and_canonical_equivalence() {
        let mut inv = fixture();
        add(&mut inv, 1, false, Some("eng"), Some("en"), Some("INGLÉS"));
        let d = decision(&inv, 1);
        assert_eq!(d.suggestions.unwrap().name.as_deref(), Some("Inglés"));
        assert!(!d.reasons.iter().any(|r| r == "name_collision"));
        for title in ["INGLE\u{301}S", "Ingle\u{301}s"] {
            let mut inv = fixture();
            add(
                &mut inv,
                1,
                false,
                Some("eng"),
                Some("en"),
                Some("English SRT"),
            );
            add(&mut inv, 2, false, Some("eng"), Some("en"), Some(title));
            let before = inv.clone();
            let d = decision(&inv, 1);
            assert!(d.suggestions.is_none());
            assert!(d.reasons.iter().any(|r| r == "name_collision"));
            assert_eq!(inv, before);
        }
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
    fn decision(inv: &Inventory, id: u64) -> Decision {
        decisions(inv, &report(inv), LibraryKind::Anime)
            .remove(&uid(id))
            .unwrap()
    }

    #[test]
    fn review_can_report_corroborated_technical_spelling_and_an_independent_tag() {
        for (title, raw, codec_id, expected) in [
            ("English [AAC 5.1]", "aac", "A_AAC", "Inglés (AAC 5.1)"),
            ("Dolby Digital 5.1", "ac3", "A_AC3", "Inglés (AC-3 5.1)"),
            ("English | DD+ 5.1", "eac3", "A_EAC3", "Inglés (E-AC-3 5.1)"),
            (
                "5.1 - Dolby TrueHD",
                "truehd",
                "A_TRUEHD",
                "Inglés (TrueHD 5.1)",
            ),
        ] {
            let mut inv = fixture();
            add(&mut inv, 1, true, None, Some("en-GB"), Some(title));
            inv.streams[0].ffprobe.0["codec_name"] = json!(raw);
            inv.tracks[0].mkvmerge.0["properties"]["codec_id"] = json!(codec_id);
            let before = inv.clone();
            let d = decision(&inv, 1);
            assert_eq!(inv, before);
            assert_eq!(d.advice, Advice::Review);
            assert_eq!(d.reasons, ["existing_title"]);
            let s = d.suggestions.unwrap();
            assert_eq!(s.name.as_deref(), Some(expected), "{title}");
            assert_eq!(s.language.as_deref(), Some("eng"));
            assert_eq!(s.language_ietf, None); // do not shorten the existing en-GB
            inv.tracks[0].mkvmerge.0["properties"]["track_name"] = json!(s.name);
            inv.streams[0].ffprobe.0["tags"]["title"] = json!(s.name);
            inv.tracks[0].mkvmerge.0["properties"]["language"] = json!(s.language);
            inv.streams[0].ffprobe.0["tags"]["language"] = json!(s.language);
            assert_eq!(decision(&inv, 1).suggestions, None);
        }
    }

    fn stereo_title(iso: &str, ietf: Option<&str>, title: &str) -> Inventory {
        let mut inv = fixture();
        add(&mut inv, 1, true, Some(iso), ietf, Some(title));
        inv.streams[0].ffprobe.0["channels"] = json!(2);
        inv.streams[0].ffprobe.0["channel_layout"] = json!("stereo");
        inv
    }

    #[test]
    fn slash_audio_titles_suggest_only_corroborated_names() {
        for (iso, tag, title, raw, codec_id, expected) in [
            (
                "eng",
                "en",
                "English / AAC / Stereo",
                "aac",
                "A_AAC",
                "Inglés (AAC 2.0)",
            ),
            (
                "jpn",
                "ja",
                "2.0 / Japanese / Dolby Digital Plus",
                "eac3",
                "A_EAC3",
                "Japonés (E-AC-3 2.0)",
            ),
            (
                "spa",
                "es-419",
                "Spanish / AAC / Stereo",
                "aac",
                "A_AAC",
                "Español Latino (AAC 2.0)",
            ),
        ] {
            let mut inv = stereo_title(iso, Some(tag), title);
            inv.streams[0].ffprobe.0["codec_name"] = json!(raw);
            inv.tracks[0].mkvmerge.0["properties"]["codec_id"] = json!(codec_id);
            let d = decision(&inv, 1);
            assert_eq!(d.advice, Advice::Review);
            assert_eq!(d.reasons, ["existing_title"]);
            assert_eq!(
                d.suggestions.unwrap(),
                MetadataSuggestions {
                    name: Some(expected.into()),
                    ..Default::default()
                }
            );
            inv.tracks[0].mkvmerge.0["properties"]["track_name"] = json!(expected);
            inv.streams[0].ffprobe.0["tags"]["title"] = json!(expected);
            assert_eq!(decision(&inv, 1).suggestions, None);
        }
        let inv = stereo_title("spa", None, "Spanish / AAC / Stereo");
        assert_eq!(report(&inv).by_uid[&uid(1)].region, None);
        assert_eq!(decision(&inv, 1).suggestions, None);
    }

    #[test]
    fn slash_audio_titles_do_not_override_meaningful_or_unverified_metadata() {
        for title in [
            "English / AAC / 5.1",
            "English / FLAC / Stereo",
            "Japanese / AAC / Stereo",
            "English / AAC-LC / Stereo",
            "English / AAC / Stereo Commentary",
            "English / AAC / Stereo / Theatrical",
            "English (UK) / AAC / Stereo",
            "English / AAC / AAC",
            "English AAC / Stereo",
            "English/AAC/Stereo",
            "English / AAC / Stereo /",
        ] {
            let inv = stereo_title("eng", Some("en"), title);
            assert_eq!(decision(&inv, 1).suggestions, None, "{title}");
        }
        let inv = stereo_title("eng", Some("en"), "English / AAC / Stereo");
        let mut no_layout = inv.clone();
        no_layout.streams[0].ffprobe.0.remove("channel_layout");
        let mut wrong_count = inv.clone();
        wrong_count.streams[0].ffprobe.0["channels"] = json!(6);
        let mut commentary = inv.clone();
        commentary.tracks[0].mkvmerge.0["properties"]["flag_commentary"] = json!(true);
        let mut different_title = inv.clone();
        different_title.streams[0].ffprobe.0["tags"]["title"] = json!("English");
        for inv in [no_layout, wrong_count, commentary, different_title] {
            let d = decision(&inv, 1);
            assert_eq!(d.advice, Advice::Review);
            assert_eq!(d.suggestions, None);
        }
        let mut collision = inv;
        add(
            &mut collision,
            2,
            true,
            Some("eng"),
            Some("en"),
            Some("INGLE\u{301}S (AAC 2.0)"),
        );
        let d = decision(&collision, 1);
        assert_eq!(d.advice, Advice::Review);
        assert_eq!(d.suggestions, None);
        assert!(d.reasons.iter().any(|r| r == "name_collision"));
    }

    #[test]
    fn fields_remain_independent_for_unknown_titles_roles_or_incomplete_layout() {
        for title in [
            "AAC 7.1",
            "DTS-HD MA 5.1",
            "English AAC 5.1 Atmos",
            "AAC 5.1 theatrical",
            "AAC-LC",
            "AAC 5.1 @ 640 kbps",
            "AAC stereo",
            "Commentary",
            "Full",
        ] {
            let mut inv = fixture();
            add(&mut inv, 1, true, Some("eng"), None, Some(title));
            if title == "Commentary" {
                inv.tracks[0].mkvmerge.0["properties"]["flag_commentary"] = json!(true);
                inv.streams[0].ffprobe.0["disposition"]["comment"] = json!(1);
            }
            let s = decision(&inv, 1).suggestions.unwrap();
            assert_eq!(s.name, None, "{title}");
            assert_eq!(s.language_ietf.as_deref(), Some("en"));
        }
        let mut inv = fixture();
        add(&mut inv, 1, true, Some("eng"), None, Some("AAC 5.1"));
        inv.streams[0].ffprobe.0.remove("channel_layout");
        let d = decision(&inv, 1);
        assert_eq!(d.advice, Advice::Review);
        assert_eq!(d.suggestions.unwrap().name, None);
        inv.streams[0]
            .ffprobe
            .0
            .insert("channel_layout".into(), json!("5.1"));
        inv.streams[0].ffprobe.0["tags"]["title"] = json!("English");
        assert_eq!(decision(&inv, 1).suggestions.unwrap().name, None);
    }

    #[test]
    fn local_declarations_only_for_spanish_and_no_lost_region_script_or_variant() {
        for (tag, display) in [
            ("es-ES", "Español"),
            ("es-419", "Español Latino"),
            ("es-MX", "Español Latino"),
        ] {
            let mut inv = fixture();
            add(&mut inv, 1, false, Some("spa"), None, Some("Spanish SRT"));
            add(&mut inv, 2, false, Some("spa"), None, Some("Castellano"));
            inv.streams[0].ffprobe.0["tags"]["language"] = json!(tag);
            let d = decision(&inv, 1);
            assert_eq!(d.advice, Advice::Review);
            let s = d.suggestions.unwrap();
            assert_eq!(s.name.as_deref(), Some(display));
            assert_eq!(s.language_ietf.as_deref(), Some(tag));
            assert_eq!(s.language, None);
            assert_eq!(decision(&inv, 2).suggestions, None);
            inv.tracks[0].mkvmerge.0["properties"]["track_name"] = json!(display);
            inv.streams[0].ffprobe.0["tags"]["title"] = json!(display);
            inv.tracks[0].mkvmerge.0["properties"]["language_ietf"] = json!(tag);
            assert_eq!(decision(&inv, 1).suggestions, None);
        }
        for (tag, title) in [
            ("en-GB", "British English"),
            ("en-Latn", "English (UK edition)"),
            ("en-US-x-dub", "English"),
            ("en-GB", "German"),
            ("en-GB", "Forced"),
        ] {
            let mut inv = fixture();
            add(&mut inv, 1, false, Some("eng"), Some(tag), Some(title));
            assert_eq!(decision(&inv, 1).suggestions, None, "{tag} {title}");
        }
        let mut inv = fixture();
        add(&mut inv, 1, false, Some("eng"), None, Some("UK edition"));
        inv.streams[0].ffprobe.0["tags"]["language"] = json!("en-Latn-GB");
        assert_eq!(decision(&inv, 1).suggestions, None);
    }

    #[test]
    fn a_corroborated_technical_subtitle_is_not_an_exclusion_anchor() {
        let mut inv = fixture();
        add(
            &mut inv,
            1,
            false,
            Some("jpn"),
            Some("ja"),
            Some("Japanese [SRT]"),
        );
        add(&mut inv, 2, false, Some("fra"), Some("fr"), None);
        let ds = decisions(&inv, &report(&inv), LibraryKind::Anime);
        assert_eq!(ds[&uid(1)].advice, Advice::Review);
        assert_eq!(
            ds[&uid(1)].suggestions.as_ref().unwrap().name.as_deref(),
            Some("Japonés")
        );
        assert_eq!(ds[&uid(2)], review("no_unique_retained_subtitle"));
    }

    #[test]
    fn colliding_review_names_do_not_change_actions_or_vacate_contested_names() {
        let mut inv = fixture();
        add(&mut inv, 1, true, Some("eng"), Some("en"), None);
        add(
            &mut inv,
            2,
            true,
            Some("eng"),
            Some("en-GB"),
            Some("AAC 5.1"),
        );
        let ds = decisions(&inv, &report(&inv), LibraryKind::Movie);
        assert!(matches!(
            ds[&uid(1)].advice,
            Advice::Keep { name: None, .. }
        ));
        assert_eq!(ds[&uid(2)].advice, Advice::Review);
        assert!(ds.values().all(|d| d.suggestions.is_none() && d.reasons.iter().any(|r| r == "name_collision")));
        let mut inv = fixture();
        add(&mut inv, 1, true, Some("eng"), Some("en"), Some("Inglés"));
        add(
            &mut inv,
            2,
            false,
            Some("eng"),
            Some("en"),
            Some("English SRT"),
        );
        let ds = decisions(&inv, &report(&inv), LibraryKind::Movie);
        assert!(
            ds.values()
                .all(|d| d.advice == Advice::Review && d.suggestions.is_none())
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
