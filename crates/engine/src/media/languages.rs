//! Interpret declared track metadata only. Titles are hints; they never fill
//! a missing language, region or disposition. The raw observations stay in
//! the inventory, including both names and the spelling of specific tags.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use super::model::{
    EvidenceState, Inventory, LanguageReport, Mapping, Role, Stream, Track, TrackKind,
    TrackLanguage,
};
use super::{
    bindings::Bindings,
    iso::{canonical_base, region_subtag},
};

#[cfg(test)]
use super::model::{Blocker, BlockerCode};

/// Aggregate only evidence belonging to this UID, never track order or a
/// candidate stream. Even a blocked inventory can describe its MKV rows.
#[must_use]
pub fn analyze_languages(inventory: &Inventory) -> LanguageReport {
    bound_languages(inventory).0
}

pub(super) fn bound_languages(inventory: &Inventory) -> (LanguageReport, Bindings<'_>) {
    let mut blockers = inventory.blockers.clone();
    let view = Bindings::new(inventory, &mut blockers);
    let mut report = LanguageReport {
        source: inventory.source.clone(),
        by_uid: BTreeMap::new(),
        blockers,
    };
    for (uid, row) in &view.tracks {
        let Some(row) = row else { continue };
        let t = &inventory.tracks[*row];
        if matches!(t.kind, TrackKind::Audio | TrackKind::Subtitle) {
            report
                .by_uid
                .insert(*uid, analyze_track(t, view.streams.get(uid).copied()));
        }
    }
    (report, view)
}

#[derive(Default)]
struct Findings {
    conflict: bool,
    reasons: BTreeSet<&'static str>,
}

impl Findings {
    fn review(&mut self, reason: &'static str) {
        self.reasons.insert(reason);
    }

    fn conflict(&mut self, reason: &'static str) {
        self.conflict = true;
        self.review(reason);
    }

    fn state(&self) -> EvidenceState {
        if self.conflict {
            EvidenceState::Conflict
        } else if self.reasons.is_empty() {
            EvidenceState::Consistent
        } else {
            EvidenceState::Uncertain
        }
    }
}

#[derive(Default)]
struct Declarations {
    bases: BTreeSet<&'static str>,
    regions: BTreeSet<String>,
    scripts: BTreeSet<String>,
}

fn unspecified_language(base: &str) -> bool {
    ["und", "mul", "mis", "zxx"]
        .iter()
        .any(|s| base.eq_ignore_ascii_case(s))
}

/// Match the inventory's supported tag subset without assigning a default
/// to a malformed preferred field. A well-formed unknown is not a fallback.
#[cfg(unix)]
pub(super) fn understood_tag(tag: &str, legacy: bool) -> bool {
    if legacy && tag.len() != 3 {
        return false;
    }
    let mut findings = Findings::default();
    Declarations::default().observe(tag, legacy, &mut findings);
    findings.reasons.is_empty() || unspecified_language(tag)
}

impl Declarations {
    // Read language[-Script][-REGION]. More elaborate tags are preserved
    // verbatim and sent to review, not rewritten to this supported subset.
    fn observe(&mut self, tag: &str, iso: bool, findings: &mut Findings) {
        if tag
            .split('-')
            .any(|s| s.is_empty() || s.len() > 8 || !s.bytes().all(|c| c.is_ascii_alphanumeric()))
        {
            findings.review("malformed_language_tag");
            return;
        }
        let mut parts = tag.split('-').peekable();
        let base = parts.next().unwrap_or_default();
        if iso && parts.peek().is_some() {
            findings.review("invalid_iso639");
            return;
        }
        if unspecified_language(base) {
            findings.review("unspecified_language");
            return;
        }
        let Some(base) = canonical_base(base) else {
            findings.review("unrecognized_language");
            return;
        };
        self.bases.insert(base);
        if let Some(script) =
            parts.next_if(|s| s.len() == 4 && s.bytes().all(|b| b.is_ascii_alphabetic()))
        {
            self.scripts.insert(script.to_ascii_lowercase());
        }
        if let Some(region) = parts.next_if(|s| region_subtag(s)) {
            self.regions.insert(region.to_ascii_uppercase());
        }
        if parts.next().is_some() {
            findings.review("uninterpreted_language_subtags");
        }
    }
}

#[derive(Default)]
struct TitleHints {
    bases: BTreeSet<&'static str>,
    regions: BTreeSet<String>,
    roles: BTreeSet<Role>,
}

impl TitleHints {
    fn observe(&mut self, title: &str, findings: &mut Findings) {
        let lower = title.to_lowercase();
        let words: Vec<_> = lower
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect();
        for (i, &word) in words.iter().enumerate() {
            let base = match word {
                "spanish" | "español" | "espanol" | "castellano" => Some("es"),
                "english" | "inglés" | "ingles" => Some("en"),
                "japanese" | "japonés" | "japones" | "日本語" => Some("ja"),
                "german" | "deutsch" | "alemán" => Some("de"),
                "french" | "français" | "francés" => Some("fr"),
                "italian" | "italiano" => Some("it"),
                "portuguese" | "portugués" | "português" => Some("pt"),
                _ => None,
            };
            self.bases.extend(base);
            let region = match word {
                "castellano" | "españa" | "spain" => Some("ES"),
                "latino" | "latina" | "latam" | "latinoamericano" | "latinoamericana" => {
                    Some("419")
                }
                "mexico" | "méxico" | "mexicano" | "mexicana" => Some("MX"),
                "british" | "británico" | "britanico" | "uk" => Some("GB"),
                "usa" | "estadounidense" => Some("US"),
                _ => None,
            };
            if region.is_some() && i > 0 && matches!(words[i - 1], "not" | "non" | "no" | "sin") {
                findings.review("negated_region_title");
            } else {
                self.regions.extend(region.map(str::to_owned));
            }
            if matches!(word, "bilingual" | "bilingüe" | "multilingual") {
                findings.review("multiple_languages_in_title");
            }
            let role = match word {
                "forced" | "forzado" | "forzados" | "forzada" | "forzadas" => Role::Forced,
                "sdh" | "sordos" => Role::Sdh,
                "cc" => Role::ClosedCaptions,
                "commentary" | "comentario" | "comentarios" => Role::Commentary,
                "signs" | "songs" | "carteles" | "letreros" | "canciones" => Role::SignsSongs,
                "descriptive" | "audiodescripción" | "audiodescripcion" => Role::Descriptive,
                "original" => Role::Original,
                "full" | "completo" | "completos" | "completa" | "completas" => Role::Full,
                _ => continue,
            };
            if i > 0 && matches!(words[i - 1], "not" | "non" | "no" | "sin") {
                findings.review("negated_role_title");
            } else {
                self.roles.insert(role);
            }
        }
        for pair in words.windows(2) {
            match pair {
                ["dual", "audio"] => findings.review("multiple_languages_in_title"),
                ["american", "english"] | ["english", "us"] => {
                    self.regions.insert("US".into());
                }
                ["european", "spanish"] | ["español", "europeo"] => {
                    self.regions.insert("ES".into());
                }
                ["closed", "captions" | "captioning"] => {
                    self.roles.insert(Role::ClosedCaptions);
                }
                ["hearing", "impaired"] => {
                    self.roles.insert(Role::Sdh);
                }
                ["audio", "description"] | ["visually", "impaired"] | ["text", "descriptions"] => {
                    self.roles.insert(Role::Descriptive);
                }
                ["latin", "american" | "america"] => {
                    self.regions.insert("419".into());
                }
                _ => {}
            }
        }
        // Explicit locale tokens only (do not parse ordinary adjacent words
        // as a tag). Titles are not the IETF field.
        for token in lower.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))) {
            if let Some((base, region)) = token.split_once(['-', '_']) {
                // Free text such as “hi-fi” need not be a locale.
                if matches!(base, "es" | "en" | "ja" | "pt" | "de" | "fr" | "it")
                    && region_subtag(region)
                {
                    self.bases.extend(canonical_base(base));
                    self.regions.insert(region.to_ascii_uppercase());
                }
            }
        }
    }
}

fn same_region_or_group(a: &str, b: &str) -> bool {
    const LATIN_AMERICA: &[&str] = &[
        "AI", "AG", "AR", "AW", "BS", "BB", "BZ", "BO", "BQ", "BR", "VG", "KY", "CL", "CO", "CR",
        "CU", "CW", "DM", "DO", "EC", "SV", "FK", "GF", "GD", "GP", "GT", "GY", "HT", "HN", "JM",
        "MQ", "MX", "MS", "NI", "PA", "PY", "PE", "PR", "BL", "KN", "LC", "MF", "VC", "SX", "GS",
        "SR", "TT", "TC", "VI", "UY", "VE",
    ];
    a == b
        || (a == "419" && LATIN_AMERICA.contains(&b))
        || (b == "419" && LATIN_AMERICA.contains(&a))
}

type Object = Map<String, Value>;

fn object<'a>(parent: Option<&'a Object>, key: &str, f: &mut Findings) -> Option<&'a Object> {
    let raw = parent?.get(key)?;
    if !raw.is_object() {
        f.review("invalid_metadata_object");
    }
    raw.as_object()
}

fn text<'a>(raw: Option<&'a Value>, f: &mut Findings) -> Option<&'a str> {
    let raw = raw?;
    if !raw.is_string() {
        f.review("invalid_metadata_text");
    }
    raw.as_str()
}

fn probe_tag<'a>(tags: Option<&'a Object>, name: &str, f: &mut Findings) -> Option<&'a str> {
    let mut values = tags?
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v);
    let first = values.next()?;
    if values.any(|v| v != first) {
        f.conflict("probe_tag_disagreement");
        return None;
    }
    text(Some(first), f)
}

fn language_reading(
    d: &Declarations,
    t: &TitleHints,
    f: &mut Findings,
) -> (Option<String>, Option<String>) {
    let base = d.bases.first().copied();
    let region = d.regions.first();
    let base_conflict = d.bases.len() > 1
        || t.bases.len() > 1
        || base.is_some_and(|b| t.bases.iter().any(|&v| v != b));
    if base_conflict {
        f.conflict("language_disagreement");
    }
    if base.is_none() {
        f.review("missing_language");
    }
    if d.scripts.len() > 1 {
        f.conflict("script_disagreement");
    }
    // A broad title hint can agree with a particular country, never replace
    // it. Two different *declared* regions are not interchangeable.
    let region_conflict = d.regions.len() > 1
        || t.regions
            .iter()
            .any(|a| t.regions.iter().any(|b| !same_region_or_group(a, b)))
        || region.is_some_and(|r| t.regions.iter().any(|v| !same_region_or_group(r, v)));
    if region_conflict {
        f.conflict("region_disagreement");
    }
    if region.is_none() && (!t.regions.is_empty() || base == Some("es")) {
        f.review("region_unconfirmed");
    }
    if base_conflict {
        (None, None)
    } else {
        (
            base.map(str::to_owned),
            region.filter(|_| !region_conflict).cloned(),
        )
    }
}

// Each pair describes one semantic bit. Two independent descriptive bits
// may contribute the same role; false on one does not cancel the other.
pub(crate) const ROLE_FLAGS: &[(Role, &str, &str)] = &[
    (Role::Forced, "forced_track", "forced"),
    (Role::Sdh, "flag_hearing_impaired", "hearing_impaired"),
    (Role::ClosedCaptions, "", "captions"),
    (Role::Commentary, "flag_commentary", "comment"),
    (Role::Descriptive, "flag_visual_impaired", "visual_impaired"),
    (Role::Descriptive, "flag_text_descriptions", "descriptions"),
    (Role::Original, "flag_original", "original"),
];

fn flag_roles(
    props: Option<&Object>,
    disposition: Option<&Object>,
    titles: &BTreeSet<Role>,
    f: &mut Findings,
) -> BTreeSet<Role> {
    assess_roles(titles, f, |_, mkv, probe, f| {
        let mkv_raw = props.and_then(|p| if mkv.is_empty() { None } else { p.get(mkv) });
        let mkv_bit = mkv_raw.and_then(Value::as_bool);
        let ff_raw = disposition.and_then(|d| d.get(probe));
        let ff_bit = ff_raw.and_then(super::inventory::disposition);
        if (mkv_raw.is_some() && mkv_bit.is_none()) || (ff_raw.is_some() && ff_bit.is_none()) {
            f.review("invalid_role_flag");
        }
        [mkv_bit, ff_bit]
    })
}

fn assess_roles(
    titles: &BTreeSet<Role>,
    f: &mut Findings,
    mut bits: impl FnMut(Role, &str, &str, &mut Findings) -> [Option<bool>; 2],
) -> BTreeSet<Role> {
    let mut roles = BTreeSet::new();
    // A title is contradicted only if every bit for that role reports false.
    let mut unknown = BTreeSet::new();
    for &(role, mkv, probe) in ROLE_FLAGS {
        let [mkv_bit, ff_bit] = bits(role, mkv, probe, f);
        if mkv_bit.zip(ff_bit).is_some_and(|(m, p)| m != p) {
            f.conflict("flag_disagreement");
        }
        if [mkv_bit, ff_bit].contains(&Some(true)) {
            roles.insert(role);
        }
        if mkv_bit.is_none() && ff_bit.is_none() {
            unknown.insert(role);
        }
    }
    for role in titles.difference(&roles) {
        match role {
            Role::Full | Role::SignsSongs => {} // no corresponding bit
            r if !unknown.contains(r) => f.conflict("title_flag_disagreement"),
            // Captioning and hearing impairment overlap but are not synonyms.
            Role::ClosedCaptions if roles.contains(&Role::Sdh) => {
                f.review("caption_role_unconfirmed");
            }
            Role::Sdh if roles.contains(&Role::ClosedCaptions) => {
                f.review("caption_role_unconfirmed");
            }
            _ => f.review("title_role_unconfirmed"),
        }
    }
    if titles.contains(&Role::Full)
        && (titles.contains(&Role::Forced) || roles.contains(&Role::Forced))
    {
        f.conflict("full_forced_disagreement");
    }
    roles
}

fn analyze_track(track: &Track, paired: Option<&Stream>) -> TrackLanguage {
    let mut f = Findings::default();
    if paired.is_none() {
        if track.mapping == Mapping::Conflict {
            f.conflict("mapping_conflict");
        } else {
            f.review("unproven_mapping");
        }
    }
    let props = object(Some(&track.mkvmerge.0), "properties", &mut f);
    let probe = paired.map(|s| &s.ffprobe.0);
    let tags = object(probe, "tags", &mut f);
    let disposition = object(probe, "disposition", &mut f);
    let iso639 = text(props.and_then(|p| p.get("language")), &mut f);
    let ietf = text(props.and_then(|p| p.get("language_ietf")), &mut f);
    let probe_language = probe_tag(tags, "language", &mut f);
    let mut d = Declarations::default();
    for (v, iso) in [(iso639, true), (ietf, false), (probe_language, false)] {
        if let Some(tag) = v {
            d.observe(tag, iso, &mut f);
        }
    }
    let mut t = TitleHints::default();
    let mut title_sources = Vec::new();
    for (source, title) in [
        (
            "mkvmerge",
            text(props.and_then(|p| p.get("track_name")), &mut f),
        ),
        ("ffprobe", probe_tag(tags, "title", &mut f)),
    ] {
        if let Some(title) = title {
            title_sources.push(source.to_owned());
            t.observe(title, &mut f);
        }
    }
    let (language, region) = language_reading(&d, &t, &mut f);
    let flags = flag_roles(props, disposition, &t.roles, &mut f);
    // Only the missing regional declaration may remain unresolved. Never
    // infer through disputed mappings, contradictory or multilingual tags.
    let inferred_variant = if f.reasons.len() == 1
        && f.reasons.contains("region_unconfirmed")
        && language.as_deref() == Some("es")
        && region.is_none()
        && t.regions.len() == 1
    {
        t.regions
            .first()
            .filter(|r| matches!(r.as_str(), "ES" | "419"))
            .map(|r| format!("es-{r}"))
    } else {
        None
    };
    TrackLanguage {
        inferred_variant,
        title_sources,
        iso639: iso639.map(str::to_owned),
        ietf: ietf.map(str::to_owned),
        probe_language: probe_language.map(str::to_owned),
        language,
        region,
        title_regions: t.regions.into_iter().collect(),
        title_roles: t.roles.into_iter().collect(),
        flag_roles: flags.into_iter().collect(),
        state: f.state(),
        reasons: f.reasons.into_iter().map(str::to_owned).collect(),
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU64;

    use super::*;
    use crate::media::model::{Metadata, SourceIdentity, TrackUid};
    use serde_json::json;

    const UID: TrackUid = TrackUid(NonZeroU64::MAX);

    fn meta(value: Value) -> Metadata {
        let Value::Object(object) = value else {
            panic!("expected object")
        };
        Metadata(object)
    }

    fn fixture(properties: Value, stream: Value) -> Inventory {
        Inventory {
            source: SourceIdentity {
                device: 10,
                inode: 20,
                size: 30,
                mtime_ns: 40,
                ctime_ns: 50,
            },
            tracks: vec![Track {
                uid: Some(UID),
                mkvmerge_id: Some(1),
                kind: TrackKind::Subtitle,
                mapping: Mapping::Unique {
                    global_index: 7,
                    type_index: 2,
                },
                mkvmerge: Metadata(Map::from_iter([("properties".into(), properties)])),
            }],
            streams: vec![Stream {
                global_index: Some(7),
                kind: TrackKind::Subtitle,
                ffprobe: meta(stream),
            }],
            mkvmerge: Metadata::default(),
            ffprobe: Metadata::default(),
            blockers: vec![],
        }
    }

    fn row(props: Value, stream: Value) -> TrackLanguage {
        let report = analyze_languages(&fixture(props, stream));
        assert_eq!(report.blockers, []);
        report.by_uid[&UID].clone()
    }

    #[test]
    fn malformed_region_and_ambiguous_names_are_not_conclusions() {
        let t = row(json!({"language_ietf":"es-MX-"}), json!({}));
        assert_eq!((t.language, t.region), (None, None));
        assert_eq!(t.ietf.as_deref(), Some("es-MX-"));
        assert_eq!(t.state, EvidenceState::Uncertain);
        for title in ["Non-forced", "Dual Audio", "Bilingüe"] {
            let t = row(json!({"language":"eng", "track_name":title}), json!({}));
            assert_eq!(t.state, EvidenceState::Uncertain);
            assert_eq!(t.title_roles, []);
        }
        let t = row(
            json!({"language_ietf":"en-GB"}),
            json!({"tags":{"title":"American English"}}),
        );
        assert_eq!(t.state, EvidenceState::Conflict);
        assert_eq!(t.region, None);
        let t = row(json!({"language":"ast"}), json!({}));
        assert_eq!(t.language.as_deref(), Some("ast"));
    }

    #[test]
    fn regional_declarations_preserve_specificity_and_provenance() {
        for (iso, ietf, probe, base, expected) in [
            ("spa", "es-MX", "spa", "es", "MX"),
            ("SPA", "es-419", "es", "es", "419"),
            ("eng", "en-gb", "en", "en", "GB"),
            ("chi", "zh-Hant-TW", "zho", "zh", "TW"),
            ("jpn", "ja-JP", "ja", "ja", "JP"),
            ("fre", "fr", "fra-CA", "fr", "CA"),
        ] {
            let r = row(
                json!({"language":iso,"language_ietf":ietf}),
                json!({"tags":{"language":probe}}),
            );
            assert_eq!(r.iso639.as_deref(), Some(iso));
            assert_eq!(r.ietf.as_deref(), Some(ietf));
            assert_eq!(r.probe_language.as_deref(), Some(probe));
            assert_eq!(r.language.as_deref(), Some(base));
            assert_eq!(r.region.as_deref(), Some(expected));
            assert_eq!(r.state, EvidenceState::Consistent);
        }
        let extended = row(json!({"language_ietf":"es-MX-x-doblaje"}), json!({}));
        assert_eq!(extended.ietf.as_deref(), Some("es-MX-x-doblaje"));
        assert_eq!(extended.state, EvidenceState::Uncertain);
    }

    #[test]
    fn generic_spanish_never_authorizes_a_regional_retag() {
        for (title, hints) in [
            ("Español", vec![]),
            ("Castellano", vec!["ES"]),
            ("Latino", vec!["419"]),
            ("es-MX", vec!["MX"]),
        ] {
            let r = row(json!({"language":"spa"}), json!({"tags":{"TITLE":title}}));
            assert_eq!(r.language.as_deref(), Some("es"));
            assert_eq!(r.region, None);
            assert_eq!(r.ietf, None);
            assert_eq!(r.title_regions, hints);
            assert_eq!(r.state, EvidenceState::Uncertain);
        }
        let r = row(
            json!({"language":"spa", "language_ietf":"es-MX", "track_name":"Español Latino"}),
            json!({}),
        );
        assert_eq!(r.title_regions, ["419"]);
        assert_eq!(r.region.as_deref(), Some("MX"));
        assert_eq!(r.state, EvidenceState::Consistent);
    }

    #[test]
    fn neither_names_nor_unverified_predictions_fill_missing_declarations() {
        let r = row(
            json!({"track_name":"English", "prediction":{"language":"eng"}}),
            json!({"tags":{"model_language":"ja", "confidence":1}, "channels":8}),
        );
        assert_eq!(r.language, None);
        assert_eq!(r.region, None);
        assert_eq!(r.state, EvidenceState::Uncertain);
        assert_eq!(r.flag_roles, []);
        assert_eq!(r.title_roles, []);
        for tag in ["und", "mis", "mul", "zxx", "", "x-en", "qnotenglish"] {
            let r = row(json!({"language_ietf":tag}), json!({}));
            assert_eq!(r.language, None);
            assert_eq!(r.ietf.as_deref(), Some(tag));
            assert_eq!(r.state, EvidenceState::Uncertain);
        }
    }

    #[test]
    fn contradictions_dominate_even_if_another_observation_is_missing_or_invalid() {
        let r = row(
            json!({"language":"eng", "language_ietf":"es-ES", "track_name":"Castellano", "flag_original":null}),
            json!({}),
        );
        assert_eq!(r.state, EvidenceState::Conflict);
        assert_eq!((r.language, r.region), (None, None));
        assert!(r.reasons.contains(&"language_disagreement".into()));
        for (mkv, ff) in [
            (
                json!({"language_ietf":"es-MX"}),
                json!({"tags":{"language":"es-ES"}}),
            ),
            (
                json!({"language_ietf":"es-419"}),
                json!({"tags":{"title":"Castellano"}}),
            ),
            (
                json!({"language":"spa", "track_name":"Castellano"}),
                json!({"tags":{"title":"Español Latino"}}),
            ),
            (
                json!({"language_ietf":"zh-Hans"}),
                json!({"tags":{"language":"zh-Hant"}}),
            ),
            (
                json!({"language":"eng"}),
                json!({"tags":{"title":"Japonés"}}),
            ),
            (
                json!({}),
                json!({"tags":{"language":"ja", "LANGUAGE":"en"}}),
            ),
        ] {
            assert_eq!(row(mkv, ff).state, EvidenceState::Conflict);
        }
    }

    #[test]
    fn title_only_roles_are_not_flags_and_unnamed_does_not_mean_full() {
        for (name, role) in [
            ("Forzados", Role::Forced),
            ("SDH", Role::Sdh),
            ("CC", Role::ClosedCaptions),
            ("Comentarios", Role::Commentary),
            ("Audio description", Role::Descriptive),
            ("Original", Role::Original),
        ] {
            let r = row(json!({"language":"eng"}), json!({"tags":{"TITLE": name}}));
            assert_eq!(r.title_roles, [role]);
            assert_eq!(r.flag_roles, []);
            assert_eq!(r.state, EvidenceState::Uncertain);
        }
        let r = row(
            json!({"language":"jpn", "track_name":"Signs & Songs (Carteles)"}),
            json!({}),
        );
        assert_eq!(r.title_roles, [Role::SignsSongs]);
        assert_eq!(r.flag_roles, []);
        let r = row(
            json!({"language":"eng", "track_name":"Unforced Hi-Fi successful"}),
            json!({}),
        );
        assert_eq!(r.title_roles, []);
        assert_eq!(r.state, EvidenceState::Consistent);
    }

    #[test]
    fn compare_actual_flag_values_without_conflating_accessibility_roles() {
        for (mkv, ff, state) in [
            (
                json!({"language":"eng", "track_name":"Full", "forced_track":true}),
                json!({}),
                EvidenceState::Conflict,
            ),
            (
                json!({"language":"eng", "forced_track":true}),
                json!({"disposition":{"forced":0}}),
                EvidenceState::Conflict,
            ),
            (
                json!({"language":"eng", "track_name":"Forced", "forced_track":false}),
                json!({}),
                EvidenceState::Conflict,
            ),
            (
                json!({"language":"eng", "flag_original":1}),
                json!({"disposition":{"forced":false}}),
                EvidenceState::Uncertain,
            ),
            (
                json!({"language":"eng", "flag_hearing_impaired":null}),
                json!({"disposition":{"comment":"1"}}),
                EvidenceState::Uncertain,
            ),
        ] {
            assert_eq!(row(mkv, ff).state, state);
        }
        let r = row(
            json!({"language":"eng", "track_name":"CC", "flag_hearing_impaired":true}),
            json!({"disposition":{"hearing_impaired":1}}),
        );
        assert_eq!(r.title_roles, [Role::ClosedCaptions]);
        assert_eq!(r.flag_roles, [Role::Sdh]);
        assert_eq!(r.state, EvidenceState::Uncertain);
        let r = row(
            json!({"language":"eng", "track_name":"Commentary"}),
            json!({"disposition":{"comment":1,"original":1,"descriptions":1,"visual_impaired":0}}),
        );
        assert_eq!(
            r.flag_roles,
            [Role::Commentary, Role::Descriptive, Role::Original]
        );
        assert_eq!(r.title_roles, [Role::Commentary]);
        assert_eq!(r.state, EvidenceState::Consistent);
    }

    #[test]
    fn duplicate_or_missing_uid_is_not_a_key_even_across_kinds() {
        let mut inv = fixture(json!({}), json!({}));
        let mut video = inv.tracks[0].clone();
        video.kind = TrackKind::Video;
        let mut missing = inv.tracks[0].clone();
        missing.uid = None;
        inv.tracks.extend([missing, video]);
        let r = analyze_languages(&inv);
        assert!(r.by_uid.is_empty());
        assert!(
            r.blockers
                .iter()
                .any(|b| b.code == BlockerCode::InvalidIdentity && b.uid.is_none())
        );
    }

    #[test]
    fn ambiguous_missing_disputed_or_wrong_kind_never_borrows_probe_evidence() {
        let inv = fixture(
            json!({"language":"eng"}),
            json!({"tags":{"language":"spa","title":"CC"}, "disposition":{"forced":1}}),
        );
        let mut variants = vec![];
        for mapping in [
            Mapping::Missing,
            Mapping::Conflict,
            Mapping::Ambiguous {
                global_indices: vec![7],
            },
        ] {
            let mut v = inv.clone();
            v.tracks[0].mapping = mapping;
            variants.push(v);
        }
        let mut ambiguous = inv.clone();
        let mut claimant = ambiguous.tracks[0].clone();
        claimant.uid = None;
        claimant.mapping = Mapping::Ambiguous {
            global_indices: vec![7, 9],
        };
        ambiguous.tracks.push(claimant);
        variants.push(ambiguous);
        let mut duplicate = inv.clone();
        duplicate.streams.push(duplicate.streams[0].clone());
        variants.push(duplicate);
        let mut wrong = inv;
        wrong.streams[0].kind = TrackKind::Video;
        variants.push(wrong);
        for mut inv in variants {
            let upstream = Blocker {
                code: BlockerCode::MissingEvidence,
                uid: None,
                field: "chapters".into(),
            };
            inv.blockers.push(upstream.clone());
            let r = analyze_languages(&inv);
            assert!(r.blockers.contains(&upstream));
            let t = &r.by_uid[&UID];
            assert_eq!(t.probe_language, None);
            assert_eq!(t.language.as_deref(), Some("en"));
            assert!(t.title_roles.is_empty() && t.flag_roles.is_empty());
            assert_ne!(t.state, EvidenceState::Consistent);
        }
    }

    #[test]
    fn repeated_analysis_is_stable_and_does_not_mutate_evidence() {
        let mut inv = fixture(
            json!({"language":"spa", "language_ietf":"es-MX", "track_name":"Latino Forzados", "forced_track":true}),
            json!({"tags":{"title":"Español (es-MX) Forzados"}}),
        );
        inv.tracks[0].kind = TrackKind::Audio;
        inv.streams[0].kind = TrackKind::Audio;
        let before = inv.clone();
        let r = analyze_languages(&inv);
        assert_eq!(r.source, before.source);
        assert_eq!(r.by_uid[&UID].state, EvidenceState::Consistent);
        assert_eq!(
            serde_json::to_string(&r).unwrap(),
            serde_json::to_string(&analyze_languages(&inv)).unwrap()
        );
        assert_eq!(inv, before);
    }
}
