use super::{EffectiveLanguage, PhysicalTrack, iso};

/// Positive tool agreement on declarations in this physical entry. Neither
/// field says the track is eligible for an edit (including when both agree).
#[derive(Debug, Default, Eq, PartialEq)]
pub struct Corroboration {
    /// Both bound probes publish the exact physically present name.
    pub name: bool,
    /// Bibliographic ISO and base[-REGION] supported by the physical spelling
    /// and bound probes. No default, title-derived region or lost suffix.
    pub language_pair: Option<(&'static str, String)>,
}

/// The caller has already interpreted the tags and ruled out conflicts. We
/// check whether the projected base and region *suffice* to express all the
/// observations without loss; no attempt to interpret or canonicalize tails.
pub(super) fn language_pair(
    fields: &PhysicalTrack,
    selected: EffectiveLanguage<'_>,
    base: &str,
    region: Option<&str>,
    [iso, ietf, ff]: [Option<&str>; 3],
) -> Option<(&'static str, String)> {
    let EffectiveLanguage::Declared(_, raw) = selected else {
        return None;
    };
    let compatible = |s: &str| {
        let (head, suffix) = s.split_once('-').map_or((s, None), |(a, b)| (a, Some(b)));
        iso::canonical_base(head) == Some(base)
            && suffix.is_none_or(|s| region.is_some_and(|r| r.eq_ignore_ascii_case(s)))
    };
    // Every declared physical field must have a matching MKV observation;
    // independently require an FF language (which often gives only the base).
    for (declared, seen) in [
        (fields.language.as_deref(), iso),
        (fields.language_bcp47.as_deref(), ietf),
    ] {
        if let Some(s) = declared
            && (!compatible(s) || !s.eq_ignore_ascii_case(seen?))
        {
            return None;
        }
    }
    if !compatible(raw) || !compatible(ff?) || ![iso, ietf].into_iter().flatten().all(compatible) {
        return None;
    }
    Some((
        iso::bibliographic_code(base)?,
        region.map_or_else(|| base.to_owned(), |r| format!("{base}-{r}")),
    ))
}
