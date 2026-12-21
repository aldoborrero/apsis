//! Read-only projection of an identity-bound `TrackEntry` observation. No wire
//! representation and no conversion to an inventory, recommendation or plan.
mod agreement;
use super::{
    BTreeMap, BTreeSet, Bindings, Declarations, EvidenceState, Findings, Inventory, Mapping,
    ROLE_FLAGS, Role, Stream, TitleHints, Track, TrackKind, TrackUid, Value, assess_roles,
    language_reading, object, probe_tag, text, unspecified_language,
};
use crate::media::{
    inventory, iso,
    model::{Blocker, SourceIdentity},
    validation::physical::{PhysicalEntry, PhysicalTrack, TrackObservation},
};
pub use agreement::Corroboration;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LanguageElement {
    Legacy,
    Bcp47,
}

/// Which spelling wins under RFC 9559 §12. `Uninterpreted` retains even an
/// empty preferred element; consumers must not fall through to the loser.
/// `Declared` is a supported reading, not certification by the IANA registry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EffectiveLanguage<'a> {
    DefaultEnglish,
    Declared(LanguageElement, &'a str),
    Uninterpreted(LanguageElement, &'a str),
}

impl<'a> EffectiveLanguage<'a> {
    /// Effective spelling, never a semantic declaration. No fallback for an
    /// unsupported or malformed preferred field.
    #[must_use]
    pub fn value(self) -> Option<&'a str> {
        match self {
            Self::DefaultEnglish => Some("eng"),
            Self::Declared(_, raw) => Some(raw),
            Self::Uninterpreted(_, _) => None,
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub struct EffectiveTrack<'a> {
    pub enabled: bool,
    pub default: bool,
    pub lacing: bool,
    /// None means not applicable (not a subtitle), not false.
    pub forced: Option<bool>,
    // These five have no schema default. None means unspecified.
    pub hearing_impaired: Option<bool>,
    pub visual_impaired: Option<bool>,
    pub text_descriptions: Option<bool>,
    pub original: Option<bool>,
    pub commentary: Option<bool>,
    /// No default or title synthesis; a present empty name stays present.
    pub name: Option<&'a str>,
    pub language: EffectiveLanguage<'a>,
}

#[derive(Debug, Eq, PartialEq)]
pub struct SemanticEvidence {
    /// Declarations only. A title, default or probe never supplies a value.
    pub language: Option<String>,
    pub region: Option<String>,
    pub title_regions: BTreeSet<String>,
    pub title_roles: BTreeSet<Role>,
    pub flag_roles: BTreeSet<Role>,
    pub state: EvidenceState,
    pub reasons: BTreeSet<&'static str>,
}

#[derive(Debug, Eq, PartialEq)]
pub struct ProjectedTrack<'a> {
    pub physical: &'a PhysicalEntry,
    pub effective: EffectiveTrack<'a>,
    pub evidence: SemanticEvidence,
    pub corroboration: Corroboration,
}

#[derive(Debug, Eq, PartialEq)]
pub struct Projection<'a> {
    pub source: &'a SourceIdentity,
    pub by_uid: BTreeMap<TrackUid, ProjectedTrack<'a>>,
    /// None: standalone projection. Some: original and binder diagnostics;
    /// projection never clears inventory blockers.
    pub inventory_blockers: Option<Vec<Blocker>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BindingError {
    Source,
    UidSet,
    Uid(TrackUid),
    Number(TrackUid),
    Kind(TrackUid),
    StreamAddress(TrackUid),
}

/// Project all rows or none. Bind an optional inventory by stat identity,
/// complete unique UID set and `TrackType`; check original identity properties
/// when published. `TrackNumber` is never a mkvmerge id or `FFmpeg` stream index.
/// Callers must bound inventories separately: blocker cloning and binding index
/// the supplied inventory (including streams and candidates) before the UID-set
/// check; the physical reader's track limit does not bound this work.
pub fn project<'a>(
    obs: &'a TrackObservation,
    inv: Option<&Inventory>,
) -> Result<Projection<'a>, BindingError> {
    let mut blockers = inv.map(|i| i.blockers.clone());
    let bindings = if let (Some(i), Some(b)) = (inv, blockers.as_mut()) {
        if obs.source != i.source {
            return Err(BindingError::Source);
        }
        Some((i, Bindings::new(i, b)))
    } else {
        None
    };
    let by_uid = project_rows(obs, bindings.as_ref().map(|(i, v)| (*i, v)), project_row)?;
    Ok(Projection {
        source: &obs.source,
        by_uid,
        inventory_blockers: blockers,
    })
}

/// The policy binder has already checked the complete inventory and built the
/// unique address index. Reuse it rather than correlating the same tools twice.
pub(crate) fn project_rows<'a, T>(
    obs: &'a TrackObservation,
    bindings: Option<(&Inventory, &Bindings<'_>)>,
    row: impl Fn(&'a PhysicalEntry, Option<(&Track, Option<&Stream>)>) -> T,
) -> Result<BTreeMap<TrackUid, T>, BindingError> {
    if let Some((inv, v)) = bindings {
        if obs.source != inv.source {
            return Err(BindingError::Source);
        }
        if v.has_anonymous_tracks
            || v.tracks.keys().ne(obs.entries.keys())
            || v.tracks.values().any(Option::is_none)
        {
            return Err(BindingError::UidSet);
        }
    }
    let mut by_uid = BTreeMap::new();
    for (&uid, entry) in &obs.entries {
        let probe = if let Some((i, v)) = &bindings {
            let t = v
                .tracks
                .get(&uid)
                .copied()
                .flatten()
                .and_then(|index| i.tracks.get(index))
                .ok_or(BindingError::UidSet)?;
            check_address(uid, entry, t)?;
            let stream = v.streams.get(&uid).copied();
            if let Some(s) = stream
                && (s
                    .ffprobe
                    .0
                    .get("index")
                    .is_some_and(|n| n.as_u64() != s.global_index.map(u64::from))
                    || s.ffprobe
                        .0
                        .get("codec_type")
                        .is_some_and(|v| inventory::kind(Some(v), false) != t.kind))
            {
                return Err(BindingError::StreamAddress(uid));
            }
            Some((t, stream))
        } else {
            None
        };
        by_uid.insert(uid, row(entry, probe));
    }
    Ok(by_uid)
}

fn check_address(uid: TrackUid, entry: &PhysicalEntry, t: &Track) -> Result<(), BindingError> {
    let props = t.mkvmerge.0.get("properties");
    if props.is_some_and(|p| !p.is_object())
        || props
            .and_then(|p| p.get("uid"))
            .is_some_and(|v| inventory::uid(Some(v)) != Some(uid))
    {
        return Err(BindingError::Uid(uid));
    }
    if props
        .and_then(|p| p.get("number"))
        .is_some_and(|n| n.as_u64() != Some(entry.number))
    {
        return Err(BindingError::Number(uid));
    }
    let kind = match entry.track_type {
        1 => TrackKind::Video,
        2 => TrackKind::Audio,
        17 => TrackKind::Subtitle,
        33 => TrackKind::Data,
        // Two generic "other" observations do not prove the same class.
        _ => return Err(BindingError::Kind(uid)),
    };
    if kind != t.kind
        || t.mkvmerge
            .0
            .get("type")
            .is_some_and(|v| inventory::kind(Some(v), true) != kind)
    {
        return Err(BindingError::Kind(uid));
    }
    Ok(())
}

fn declared<'a>(
    raw: &'a str,
    element: LanguageElement,
    f: &mut Findings,
) -> (EffectiveLanguage<'a>, Declarations) {
    let (base, suffix) = raw
        .split_once('-')
        .map_or((raw, None), |(s, t)| (s, Some(t)));
    let nonspecific = unspecified_language(base);
    if element == LanguageElement::Legacy
        && ((!iso::bibliographic(base) && !nonspecific)
            || suffix.is_some_and(|r| r.len() != 2 || !iso::region_subtag(r)))
    {
        f.review("invalid_or_unsupported_legacy_language");
        return (
            EffectiveLanguage::Uninterpreted(element, raw),
            Declarations::default(),
        );
    }
    let mut local = Findings::default();
    let mut parsed = Declarations::default();
    parsed.observe(raw, false, &mut local);
    // Keep supported declarations separate from partial parse results. A
    // private-use/variant tail may be valid but we do not interpret it here.
    let understood = local.reasons.is_empty() || (nonspecific && suffix.is_none());
    f.reasons.extend(local.reasons);
    if understood {
        (EffectiveLanguage::Declared(element, raw), parsed)
    } else {
        (
            EffectiveLanguage::Uninterpreted(element, raw),
            Declarations::default(),
        )
    }
}

// RFC 8794 §6.1 applies the schema default only at zero payload length.
// A nonempty payload of NUL padding still has a (possibly unsupported) spelling.
fn legacy_spelling(fields: &PhysicalTrack) -> Option<&str> {
    fields
        .language
        .as_deref()
        .filter(|_| !fields.language_empty_element)
}

fn project_row<'a>(
    entry: &'a PhysicalEntry,
    probe: Option<(&Track, Option<&Stream>)>,
) -> ProjectedTrack<'a> {
    native_track(entry, probe).0
}

/// Additional policy facts from the same interpretation. A corroborated bare
/// declaration with an unresolved region is not a renderable language pair.
pub(crate) struct PolicyNotes {
    pub(crate) bare_language: bool,
    pub(crate) negates_original: bool,
}

pub(crate) fn native_track<'a>(
    entry: &'a PhysicalEntry,
    probe: Option<(&Track, Option<&Stream>)>,
) -> (ProjectedTrack<'a>, PolicyNotes) {
    let p = &entry.fields;
    let mut f = Findings::default();
    let legacy = legacy_spelling(p).map(|s| declared(s, LanguageElement::Legacy, &mut f));
    let (selected, mut declarations, shadowed) = if let Some(raw) = &p.language_bcp47 {
        let (selected, preferred) = declared(raw, LanguageElement::Bcp47, &mut f);
        (selected, preferred, legacy.map(|(_, d)| d))
    } else {
        let (selected, preferred) =
            legacy.unwrap_or((EffectiveLanguage::DefaultEnglish, Declarations::default()));
        (selected, preferred, None)
    };
    let effective = EffectiveTrack {
        enabled: p.enabled.unwrap_or(true),
        default: p.default.unwrap_or(true),
        lacing: p.lacing.unwrap_or(true),
        forced: (entry.track_type == 17).then(|| p.forced.unwrap_or(false)),
        hearing_impaired: p.hearing_impaired,
        visual_impaired: p.visual_impaired,
        text_descriptions: p.text_descriptions,
        original: p.original,
        commentary: p.commentary,
        name: p.name.as_deref(),
        language: selected,
    };
    let mut hints = TitleHints::default();
    if let Some(s) = &p.name {
        hints.observe(s, &mut f);
    }
    let (mut language, mut region) = language_reading(&declarations, &hints, &mut f);
    // The ignored declaration can reveal conflict, never add specificity.
    if let Some(old) = shadowed {
        declarations.bases.extend(old.bases);
        declarations.regions.extend(old.regions);
        declarations.scripts.extend(old.scripts);
        let (agreed_base, agreed_region) = language_reading(&declarations, &hints, &mut f);
        language = language.and(agreed_base);
        region = region.and(agreed_region);
    }
    if effective.forced.is_none() && p.forced == Some(true) {
        f.review("forced_not_applicable");
    }
    let flag_roles = assess_roles(&hints.roles, &mut f, |role, key, _, _| {
        [role_bit(&effective, role, key), None]
    });
    if hints.negates_original && flag_roles.contains(&Role::Original) {
        f.conflict("title_flag_disagreement");
    }
    let mut agreement = (Corroboration::default(), false);
    if let Some((t, s)) = probe {
        agreement = compare_tools(
            t,
            s,
            p,
            &effective,
            language.as_deref(),
            region.as_deref(),
            &mut f,
        );
        if f.reasons.contains("probe_language_disagreement")
            || f.reasons.contains("probe_tag_disagreement")
        {
            language = None;
            region = None;
        }
    }
    let (corroboration, bare_language) = agreement;
    (
        ProjectedTrack {
            physical: entry,
            effective,
            corroboration,
            evidence: SemanticEvidence {
                language,
                region,
                title_regions: hints.regions,
                title_roles: hints.roles,
                flag_roles,
                state: f.state(),
                reasons: f.reasons,
            },
        },
        PolicyNotes {
            bare_language,
            negates_original: hints.negates_original,
        },
    )
}

fn role_bit(e: &EffectiveTrack<'_>, role: Role, key: &str) -> Option<bool> {
    match role {
        Role::Forced => e.forced,
        Role::Sdh => e.hearing_impaired,
        Role::Descriptive if key == "flag_visual_impaired" => e.visual_impaired,
        Role::Descriptive => e.text_descriptions,
        Role::Commentary => e.commentary,
        Role::Original => e.original,
        _ => None,
    }
}

fn compare_bit(
    expected: Option<bool>,
    raw: Option<&Value>,
    decode: fn(&Value) -> Option<bool>,
    f: &mut Findings,
) {
    if let Some(v) = raw {
        match (expected, decode(v)) {
            (_, None) => f.review("invalid_probe_flag"),
            (Some(a), Some(b)) if a != b => f.conflict("probe_flag_disagreement"),
            (None, Some(true)) => f.review("uncorroborated_probe_flag"),
            _ => (),
        }
    }
}

fn compare_language(expected: Option<&str>, seen: Option<&str>, f: &mut Findings) {
    let Some(b) = seen else { return };
    let Some(a) = expected else {
        f.review("uncorroborated_probe_language");
        return;
    };
    if a.eq_ignore_ascii_case(b) {
        return;
    }
    let mut d = Declarations::default();
    let mut local = Findings::default();
    d.observe(a, false, &mut local);
    d.observe(b, false, &mut local);
    if !local.reasons.is_empty() {
        f.review("uncorroborated_probe_language");
    }
    language_reading(&d, &TitleHints::default(), &mut local);
    if local.conflict {
        f.conflict("probe_language_disagreement");
    }
}

// Probe metadata can contradict the reading; agreeing never creates physical
// presence or semantic declarations. Never consult an unbound FFmpeg stream.
fn compare_tools(
    t: &Track,
    paired: Option<&Stream>,
    p: &PhysicalTrack,
    e: &EffectiveTrack<'_>,
    base: Option<&str>,
    region: Option<&str>,
    f: &mut Findings,
) -> (Corroboration, bool) {
    if paired.is_none() {
        if t.mapping == Mapping::Conflict {
            f.conflict("mapping_conflict");
        } else {
            f.review("unproven_mapping");
        }
    }
    let props = object(Some(&t.mkvmerge.0), "properties", f);
    let prop = |k: &str| props.and_then(|p| p.get(k));
    let stream = paired.map(|s| &s.ffprobe.0);
    let tags = object(stream, "tags", f);
    let disposition = object(stream, "disposition", f);
    let disp = |k: &str| disposition.and_then(|d| d.get(k));
    let selected = e.language.value();
    if prop("number").is_none() {
        f.review("unverified_track_number");
    }
    let iso = text(prop("language"), f);
    // A generic eng/en may just expose the legacy field's default even when
    // an explicit BCP47 wins. There is no competing physical declaration.
    let legacy = legacy_spelling(p);
    let legacy_default = |v: Option<&str>| {
        legacy.is_none() && v.is_some_and(|s| iso::canonical_base(s) == Some("en"))
    };
    if !legacy_default(iso) {
        compare_language(legacy.or(selected), iso, f);
    }
    let ietf = text(prop("language_ietf"), f);
    compare_language(selected, ietf, f);
    let ff = probe_tag(tags, "language", f);
    if !legacy_default(ff) {
        compare_language(selected, ff, f);
    }
    let names = [text(prop("track_name"), f), probe_tag(tags, "title", f)];
    for title in names.into_iter().flatten() {
        match p.name.as_deref() {
            Some(name) if name != title => f.conflict("probe_name_disagreement"),
            None if !title.is_empty() => f.review("uncorroborated_probe_name"),
            _ => (),
        }
    }
    compare_bit(Some(e.enabled), prop("enabled_track"), Value::as_bool, f);
    compare_bit(Some(e.default), prop("default_track"), Value::as_bool, f);
    compare_bit(Some(e.default), disp("default"), inventory::disposition, f);
    for &(role, mk, ff) in ROLE_FLAGS {
        let expected = role_bit(e, role, mk);
        if !mk.is_empty() {
            compare_bit(expected, prop(mk), Value::as_bool, f);
        }
        compare_bit(expected, disp(ff), inventory::disposition, f);
        if prop(mk)
            .and_then(Value::as_bool)
            .zip(disp(ff).and_then(inventory::disposition))
            .is_some_and(|(m, p)| m != p)
        {
            f.conflict("flag_disagreement");
        }
    }
    let pair = || agreement::language_pair(p, e.language, base?, region, [iso, ietf, ff]);
    let language_pair = (f.state() == EvidenceState::Consistent)
        .then(pair)
        .flatten();
    let bare_language = region.is_none()
        && f.reasons.len() == 1
        && f.reasons.contains("region_unconfirmed")
        && pair().is_some();
    (
        Corroboration {
            name: p.name.is_some() && names.iter().all(|n| *n == p.name.as_deref()),
            language_pair,
        },
        bare_language,
    )
}

#[cfg(test)]
mod tests;
