//! The public boundary takes paired captures, not a deserializable assertion of
//! UID mappings. Source stat equality is checked before observing either capture.
#[cfg(unix)]
mod native;
mod planning;
#[cfg(unix)]
pub(crate) use native::bind_for_policy;
#[cfg(unix)]
pub use native::bind_observation;
use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{BlockCode, Gate};
use crate::media::{
    bindings::Bindings,
    inventory::build_inventory,
    languages::analyze_bound_languages,
    model::{
        Capture, EvidenceState, Inventory, LanguageReport, Role, Stream, Track, TrackKind,
        TrackLanguage, TrackUid,
    },
    policy::{
        Protection, layout_aliases, probe_tags, props, protection, technical_components, titles,
    },
};
use crate::policy::{
    Tag,
    naming::{self, AudioLayout, CodecKey, RoleKey, TitleFacts, TitleGate},
    predicates::{self, Fact, Limit, Scope, TrackFacts},
};

pub struct BoundFacts {
    #[cfg(unix)]
    replay: Option<native::Replay>,
    pub(crate) planning: crate::plan::policy::PlanEvidence,
    pub(crate) source: String,
    pub(super) container: Fact<&'static str>,
    pub(super) rows: BTreeMap<TrackUid, Row>,
    pub(super) incumbents: Vec<(Option<TrackUid>, String)>,
}

/// Prior to product I/O: caller supplies bounded, successful, metadata-only
/// observations of a pinned source (or synthetic fixtures). No file access.
pub fn bind_facts(mkv: Capture<'_>, ff: Capture<'_>) -> Result<BoundFacts, BlockCode> {
    let inv = inventory(mkv, ff)?;
    bind_inventory(&inv, |inv, view| {
        let (report, negated) = analyze_bound_languages(inv, view, vec![]);
        Ok(Readings {
            report,
            negated,
            native: BTreeMap::new(),
        })
    })
}

fn inventory(mkv: Capture<'_>, ff: Capture<'_>) -> Result<Inventory, BlockCode> {
    if mkv.source != ff.source {
        return Err(BlockCode::SourceMismatch);
    }
    if [mkv.json, ff.json]
        .iter()
        .any(|s| s.len() > 8 * 1024 * 1024)
    {
        return Err(BlockCode::CaptureLimit);
    }
    build_inventory(mkv, ff).map_err(|_| BlockCode::Inventory)
}

pub(super) struct Row {
    pub scope: Scope,
    pub index: u32,
    pub language: Fact<Tag>,
    pub region_unconfirmed: bool,
    pub codec: Fact<&'static str>,
    pub channels: Fact<u32>,
    pub layout: Fact<AudioLayout>,
    pub original: Fact<bool>,
    pub role: Fact<&'static str>,
    pub height: Fact<u32>,
    pub range: Fact<&'static str>,
    pub current: String,
    pub gate: Gate,
    pub caution: Option<&'static str>,
}

fn borrowed<T>(f: &Fact<T>) -> Fact<&T> {
    match f {
        Fact::Known(v) => Fact::Known(v),
        Fact::Conflicting => Fact::Conflicting,
        Fact::Missing => Fact::Missing,
    }
}
fn naming_fact<T>(f: Fact<T>) -> naming::Fact<T> {
    match f {
        Fact::Known(v) => naming::Fact::Corroborated(v),
        Fact::Missing => naming::Fact::Missing,
        Fact::Conflicting => naming::Fact::Conflicting,
    }
}
fn known<T>(x: Option<T>) -> Fact<T> {
    x.map_or(Fact::Missing, Fact::Known)
}
impl Row {
    pub(super) fn subject(&self) -> TrackFacts<'_> {
        let language = borrowed(&self.language).map(Tag::as_str);
        match self.scope {
            Scope::Audio => TrackFacts::Audio {
                language,
                codec: self.codec,
                channels: self.channels,
                original: self.original,
            },
            Scope::Subtitle => TrackFacts::Subtitle {
                language,
                role: self.role,
            },
            Scope::Video => TrackFacts::Video {
                dynamic_range: self.range,
                height: self.height,
            },
            Scope::File => unreachable!("file is never a bound track"),
        }
    }
    pub(super) fn title(&self) -> (TitleFacts<'_>, TitleGate<'_>) {
        let language = naming_fact(borrowed(&self.language));
        let facts = if self.scope == Scope::Audio {
            TitleFacts::Audio {
                language,
                codec: naming_fact(
                    self.codec
                        .map(|k| CodecKey::from_key(k).expect("admitted codec")),
                ),
                layout: naming_fact(self.layout),
            }
        } else {
            TitleFacts::Subtitle {
                language,
                role: naming_fact(
                    self.role
                        .map(|k| RoleKey::from_key(k).expect("catalogued role")),
                ),
            }
        };
        let gate = match self.gate {
            Gate::Eligible => TitleGate::Eligible {
                current: &self.current,
            },
            Gate::CompareOnly => TitleGate::CompareOnly {
                current: &self.current,
            },
            Gate::Protected if !self.current.is_empty() => TitleGate::CompareOnly {
                current: &self.current,
            },
            Gate::Protected => TitleGate::Protected,
            Gate::Uncertain => TitleGate::Uncertain,
        };
        (facts, gate)
    }
}

// A script, extension, conflicting region, or title hint is not an exact tag.
fn language(l: &TrackLanguage) -> Fact<Tag> {
    if l.state == EvidenceState::Conflict {
        return Fact::Conflicting;
    }
    // A region review alone does not erase matching bare declarations. Keep
    // the aggregate state for the title gate; do not strip qualified tags.
    let region_only = l.state == EvidenceState::Uncertain && l.reasons == ["region_unconfirmed"];
    if !(l.state == EvidenceState::Consistent || region_only)
        || l.probe_language.is_none()
        || (l.iso639.is_none() && l.ietf.is_none())
    {
        return Fact::Missing;
    }
    let Some(base) = l.language.as_deref() else {
        return Fact::Missing;
    };
    let desired = l
        .region
        .as_ref()
        .map_or_else(|| base.to_owned(), |r| format!("{base}-{r}"));
    if [&l.ietf, &l.probe_language]
        .into_iter()
        .flatten()
        .any(|s| s.contains('-') && !s.eq_ignore_ascii_case(&desired))
    {
        return Fact::Missing;
    }
    known(Tag::try_from(desired).ok())
}
fn bit_pair(t: &Track, s: &Stream, mkv_key: &str, ff_key: &str) -> Fact<bool> {
    let mk = props(t)[mkv_key].as_bool();
    let ff = s
        .ffprobe
        .0
        .get("disposition")
        .and_then(|d| d[ff_key].as_u64())
        .and_then(|n| match n {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        });
    match (mk, ff) {
        (Some(a), Some(b)) if a == b => Fact::Known(a),
        (Some(_), Some(_)) => Fact::Conflicting,
        _ => Fact::Missing,
    }
}
// A single positive flag is not an exclusive role if another protective bit
// is missing or there is an unrecognised active disposition.
fn complete_role_observation(t: &Track, s: &Stream) -> bool {
    use crate::media::languages::ROLE_FLAGS;
    let Some(dispositions) = s.ffprobe.0.get("disposition").and_then(Value::as_object) else {
        return false;
    };
    let properties = props(t);
    properties["enabled_track"].as_bool() == Some(true)
        && ROLE_FLAGS.iter().all(|&(_, mk, ff)| {
            if mk.is_empty() {
                dispositions
                    .get(ff)
                    .and_then(Value::as_u64)
                    .is_some_and(|n| n <= 1)
            } else {
                matches!(bit_pair(t, s, mk, ff), Fact::Known(_))
            }
        })
        && properties.as_object().is_some_and(|p| {
            p.iter().all(|(k, v)| {
                !k.starts_with("flag_")
                    || v.as_bool() == Some(false)
                    || ROLE_FLAGS.iter().any(|&(_, mk, _)| k == mk)
            })
        })
        && dispositions.iter().all(|(k, v)| {
            k == "default" || v.as_u64() == Some(0) || ROLE_FLAGS.iter().any(|&(_, _, ff)| k == ff)
        })
}
// A duplicate title tag or a declaration seen by only one reader is not a pair.
fn agreed_title<'a>(t: &'a Track, s: &Stream) -> Option<&'a str> {
    let title = props(t)["track_name"].as_str()?;
    let mut ff = probe_tags(s, "title");
    (ff.next().and_then(Value::as_str) == Some(title) && ff.next().is_none()).then_some(title)
}
// Unlike protective word hints, these are whole, explicit role declarations.
fn declares_role(t: &Track, s: &Stream, role: Role) -> bool {
    let declarations: &[&str] = match role {
        Role::Full => &["Full", "Completo", "Completos", "Completa", "Completas"],
        Role::SignsSongs => &["Signs & Songs", "Signs and Songs", "Carteles y canciones"],
        _ => return false,
    };
    agreed_title(t, s)
        .is_some_and(|title| declarations.iter().any(|d| title.eq_ignore_ascii_case(d)))
}
fn role(l: &TrackLanguage, t: &Track, s: &Stream) -> Fact<&'static str> {
    let all: BTreeSet<_> = l.title_roles.iter().chain(&l.flag_roles).copied().collect();
    if l.state == EvidenceState::Conflict || all.len() > 1 {
        return Fact::Conflicting;
    }
    if l.state != EvidenceState::Consistent {
        return Fact::Missing;
    }
    if all.is_empty() || !complete_role_observation(t, s) {
        return Fact::Missing;
    }
    let paired = |mk, ff| bit_pair(t, s, mk, ff) == Fact::Known(true);
    match all.first() {
        Some(Role::Forced) if paired("forced_track", "forced") => Fact::Known("forced"),
        Some(Role::Commentary) if paired("flag_commentary", "comment") => Fact::Known("commentary"),
        Some(Role::Sdh) if paired("flag_hearing_impaired", "hearing_impaired") => {
            Fact::Known("sdh")
        }
        Some(Role::Descriptive)
            if paired("flag_visual_impaired", "visual_impaired")
                || paired("flag_text_descriptions", "descriptions") =>
        {
            Fact::Known("descriptive")
        }
        Some(Role::ClosedCaptions)
            if l.title_roles.contains(&Role::ClosedCaptions)
                && l.flag_roles.contains(&Role::ClosedCaptions) =>
        {
            Fact::Known("closed_captions")
        }
        // No dedicated positive flag: require an explicit role in both titles
        // and, for full, positive evidence of an ordinary enabled text track.
        Some(r @ (Role::Full | Role::SignsSongs)) if declares_role(t, s, *r) => {
            if *r == Role::SignsSongs {
                Fact::Known("signs_songs")
            } else if crate::media::policy::ordinary(t, s, true)
                && protection(t, s, l) == Protection::None
            {
                Fact::Known("full")
            } else {
                Fact::Missing
            }
        }
        _ => Fact::Missing,
    }
}
// Recognize the complete generated name, not arbitrary fields that happen to
// match a configured label. Its language field cannot express a region.
fn generated_audio_title(row: &Row, t: &Track, s: &Stream, l: &TrackLanguage) -> bool {
    let (Fact::Known(tag), Some(iso), Fact::Known(codec), Fact::Known(channels)) =
        (&row.language, l.iso639.as_deref(), row.codec, row.channels)
    else {
        return false;
    };
    row.scope == Scope::Audio
        && crate::media::canonical_base(iso) == Some(tag.as_str())
        && matches!(row.layout, Fact::Known(_))
        && props(t)["audio_channels"].as_u64() == Some(u64::from(channels))
        && agreed_title(t, s)
            .is_some_and(|title| title == crate::track_title::track_title(iso, codec, channels))
}
fn read_row(
    scope: Scope,
    t: &Track,
    s: &Stream,
    l: Option<&TrackLanguage>,
    negates_original: bool,
    names: &[String],
) -> Row {
    let f = &s.ffprobe.0;
    let number = |k: &str| {
        known(
            f.get(k)
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .filter(|n| *n > 0),
        )
    };
    let mut row = Row {
        scope,
        index: s.global_index.expect("verified binding"),
        language: Fact::Missing,
        region_unconfirmed: false,
        codec: known(f.get("codec_name").and_then(Value::as_str).and_then(|s| {
            crate::policy::AUDIO_CODECS
                .iter()
                .copied()
                .find(|k| *k == s)
        })),
        channels: number("channels"),
        layout: known(layout_aliases(s).and_then(|a| match a[0] {
            "1.0" => Some(AudioLayout::Mono),
            "2.0" => Some(AudioLayout::Stereo),
            "5.1" => Some(AudioLayout::Surround51),
            "7.1" => Some(AudioLayout::Surround71),
            _ => None,
        })),
        original: bit_pair(t, s, "flag_original", "original"),
        role: Fact::Missing,
        height: number("height"),
        range: match f.get("color_transfer").and_then(Value::as_str) {
            Some(t) if crate::probe::hdr_transfer(t) => Fact::Known("hdr"),
            _ => Fact::Missing,
        },
        current: names.first().cloned().unwrap_or_default(),
        gate: Gate::Uncertain,
        caution: None,
    };
    let Some(l) = l else {
        return row;
    };
    let original_hint = l.title_roles.contains(&Role::Original);
    let original_flag = l.flag_roles.contains(&Role::Original);
    let dub = f
        .get("disposition")
        .is_some_and(|d| d["dub"].as_u64() == Some(1));
    // A title can contradict a positive bit; it cannot establish a negative bit.
    if (negates_original && original_flag)
        || (dub && (original_flag || original_hint))
        || (original_hint && row.original == Fact::Known(false))
    {
        row.original = Fact::Conflicting;
    }
    row.language = language(l);
    row.region_unconfirmed = l.reasons.iter().any(|r| r == "region_unconfirmed");
    if scope == Scope::Subtitle {
        row.role = role(l, t, s);
    }
    let roles = |r| l.title_roles.contains(&r) || l.flag_roles.contains(&r);
    row.caution = if roles(Role::Commentary) {
        Some("commentary_evidence")
    } else if roles(Role::Descriptive) {
        Some("descriptive_evidence")
    } else if l.reasons.iter().any(|r| r == "negated_role_title") {
        Some("negated_role_hint")
    } else {
        None
    };
    row.gate = if names.iter().any(|s| s != &row.current)
        || l.state != EvidenceState::Consistent
        || !matches!(row.language, Fact::Known(_))
    {
        Gate::Uncertain
    } else if protection(t, s, l) != Protection::None
        || !l.title_roles.is_empty()
        || !l.flag_roles.is_empty()
    {
        Gate::Protected
    } else if !(crate::media::policy::observed_audio(t, s)
        || (scope == Scope::Subtitle && crate::media::policy::ordinary(t, s, true)))
    {
        Gate::Uncertain
    } else if row.current.is_empty() {
        Gate::Eligible
    } else {
        let aliases: Vec<_> = [&l.ietf, &l.iso639, &l.probe_language]
            .into_iter()
            .filter_map(|s| s.as_deref())
            .collect();
        if technical_components(&row.current, &aliases, s) || generated_audio_title(&row, t, s, l) {
            Gate::Eligible
        } else {
            Gate::CompareOnly
        }
    };
    row
}
pub(crate) fn source_id(id: &crate::media::model::SourceIdentity) -> String {
    let mut hash = Sha256::new();
    hash.update(b"apsis:source-stat:v1\0");
    hash.update(id.device.to_be_bytes());
    hash.update(id.inode.to_be_bytes());
    hash.update(id.size.to_be_bytes());
    hash.update(id.mtime_ns.to_be_bytes());
    hash.update(id.ctime_ns.to_be_bytes());
    format!("{:x}", hash.finalize())
}
struct Readings {
    report: LanguageReport,
    negated: BTreeSet<TrackUid>,
    native: BTreeMap<TrackUid, NativeChecks>,
}

struct NativeChecks {
    consistent: bool,
    declarations: Option<crate::media::execution::AudioDeclarations>,
    original: Option<bool>,
    protections_observed: bool,
    ordinary_candidate: bool,
    default: Option<bool>,
}

fn bind_inventory(
    inv: &Inventory,
    read: impl FnOnce(&Inventory, &Bindings<'_>) -> Result<Readings, BlockCode>,
) -> Result<BoundFacts, BlockCode> {
    if inv.tracks.len().max(inv.streams.len()) > predicates::MAX_TRACKS {
        return Err(BlockCode::LimitExceeded(Limit::Tracks));
    }
    if !inv.blockers.is_empty() {
        return Err(BlockCode::Inventory);
    }
    let mut blockers = Vec::new();
    let view = Bindings::new(inv, &mut blockers);
    if !blockers.is_empty()
        || view.tracks.len() != inv.tracks.len()
        || view.streams.len() != inv.tracks.len()
        || view.streams.len() + view.unattributed.len() != inv.streams.len()
    {
        return Err(BlockCode::IncompleteJoin);
    }
    let mut incumbents = Vec::new();
    let mut names = BTreeMap::new();
    let bounded = |v: &Value| -> Result<String, BlockCode> {
        let s = v.as_str().ok_or(BlockCode::Inventory)?;
        if s.len() > predicates::MAX_FIELD_BYTES {
            return Err(BlockCode::LimitExceeded(Limit::FieldBytes));
        }
        Ok(s.to_owned())
    };
    for (&uid, s) in &view.streams {
        let t = &inv.tracks[view.tracks[&uid].ok_or(BlockCode::IncompleteJoin)?];
        for v in [props(t).get("language"), props(t).get("language_ietf")]
            .into_iter()
            .flatten()
            .chain(probe_tags(s, "language"))
        {
            bounded(v)?;
        }
        let found = titles(t, s).map(bounded).collect::<Result<Vec<_>, _>>()?;
        incumbents.extend(found.iter().cloned().map(|n| (Some(uid), n)));
        names.insert(uid, found);
    }
    for s in &view.unattributed {
        for name in probe_tags(s, "title") {
            incumbents.push((None, bounded(name)?));
        }
    }
    let Readings {
        report,
        negated,
        native,
    } = read(inv, &view)?;
    if report.source != inv.source || !report.blockers.is_empty() {
        return Err(BlockCode::IncompleteJoin);
    }
    let mut rows = BTreeMap::new();
    let mut bound_languages = 0;
    for (&uid, s) in &view.streams {
        let track = &inv.tracks[view.tracks[&uid].ok_or(BlockCode::IncompleteJoin)?];
        let scope = match track.kind {
            TrackKind::Audio => Scope::Audio,
            TrackKind::Subtitle => Scope::Subtitle,
            TrackKind::Video => Scope::Video,
            _ => continue,
        };
        let lang = if scope == Scope::Video {
            None
        } else {
            bound_languages += 1;
            Some(report.by_uid.get(&uid).ok_or(BlockCode::IncompleteJoin)?)
        };
        let mut row = read_row(scope, track, s, lang, negated.contains(&uid), &names[&uid]);
        if let Some(check) = native.get(&uid) {
            if check.original.is_none() {
                row.original = Fact::Missing;
            }
            if !check.protections_observed {
                row.role = Fact::Missing;
            }
            if !check.ordinary_candidate && matches!(row.gate, Gate::Eligible | Gate::CompareOnly) {
                row.gate = Gate::Uncertain;
            }
        }
        rows.insert(uid, row);
    }
    if bound_languages != report.by_uid.len() {
        return Err(BlockCode::IncompleteJoin);
    }
    let container = if inv.mkvmerge.0["container"]["type"] == "Matroska"
        && inv.ffprobe.0["format"]["format_name"] == "matroska"
    {
        Fact::Known("matroska")
    } else {
        Fact::Missing
    };
    Ok(BoundFacts {
        #[cfg(unix)]
        replay: None,
        planning: planning::project(inv, &view, &rows, &names, &native)?,
        source: source_id(&inv.source),
        container,
        rows,
        incumbents,
    })
}
