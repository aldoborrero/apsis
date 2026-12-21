use std::collections::{BTreeMap, BTreeSet};

use super::model::{Document, ProfileDef};
use super::{
    AudioAction, ErrorCode, ProfileId, ResolvedDocument, ResolvedProfile, RuleDef, Sourced,
    StructureError, SubtitleAction, TEMPLATE_BYTES, TemplateDef, TemplateId, TitleScope,
    WHEN_BYTES,
};

fn template_ref(
    templates: &BTreeMap<TemplateId, TemplateDef>,
    id: &TemplateId,
    scope: TitleScope,
    at: String,
) -> Result<(), StructureError> {
    match templates.get(id) {
        None => Err(StructureError::new(ErrorCode::UnknownReference, at)),
        Some(t) if t.scope != scope => Err(StructureError::new(ErrorCode::ScopeMismatch, at)),
        Some(_) => Ok(()),
    }
}

pub(super) fn document(doc: Document) -> Result<ResolvedDocument, StructureError> {
    for (id, p) in &doc.libraries {
        if !doc.profiles.contains_key(p) {
            return Err(StructureError::new(
                ErrorCode::UnknownReference,
                format!("libraries.{}", id.as_str()),
            ));
        }
    }
    for (id, t) in &doc.templates {
        if t.text.len() > TEMPLATE_BYTES {
            return Err(StructureError::limit(format!(
                "templates.{}.text",
                id.as_str()
            )));
        }
    }
    for (id, rule) in &doc.rules {
        if rule.when().len() > WHEN_BYTES {
            return Err(StructureError::limit(format!("rules.{}.when", id.as_str())));
        }
        let title = match rule {
            RuleDef::Audio(r) => match &r.action {
                AudioAction::UseTitle { template } => Some((template, TitleScope::Audio)),
                AudioAction::RequestReview { .. } => None,
            },
            RuleDef::Subtitle(r) => match &r.action {
                SubtitleAction::UseTitle { template } => Some((template, TitleScope::Subtitle)),
                SubtitleAction::RequestReview { .. } => None,
            },
            RuleDef::File(_) | RuleDef::Video(_) => None,
        };
        if let Some((template, scope)) = title {
            template_ref(
                &doc.templates,
                template,
                scope,
                format!("rules.{}.action.template", id.as_str()),
            )?;
        }
    }
    let mut profiles = BTreeMap::new();
    for id in doc.profiles.keys() {
        visit(id, &doc, &mut Vec::new(), &mut profiles)?;
    }
    Ok(ResolvedDocument {
        libraries: doc.libraries,
        profiles,
        rules: doc.rules,
        templates: doc.templates,
        naming: doc.naming.resolve()?,
    })
}

// The active path is at most eight entries. Check depth even when the parent
// was already memoized: validation must not depend on lexicographic ID order.
fn visit(
    id: &ProfileId,
    doc: &Document,
    active: &mut Vec<ProfileId>,
    done: &mut BTreeMap<ProfileId, ResolvedProfile>,
) -> Result<(), StructureError> {
    if done.contains_key(id) {
        return Ok(());
    }
    let at = || format!("profiles.{}.extends", id.as_str());
    if active.contains(id) {
        return Err(StructureError::new(ErrorCode::Cycle, at()));
    }
    if active.len() >= 8 {
        return Err(StructureError::limit(at()));
    }
    active.push(id.clone());
    let def = &doc.profiles[id];
    let mut profile = if let Some(parent) = &def.extends {
        if !doc.profiles.contains_key(parent) {
            return Err(StructureError::new(ErrorCode::UnknownReference, at()));
        }
        visit(parent, doc, active, done)?;
        let resolved = &done[parent];
        if resolved.lineage.len() >= 8 {
            return Err(StructureError::limit(at()));
        }
        resolved.clone()
    } else {
        ResolvedProfile::default()
    };
    profile.lineage.push(id.clone());
    overlay(&mut profile, id, def, doc)?;
    done.insert(id.clone(), profile);
    active.pop();
    Ok(())
}

impl<T> Sourced<T> {
    fn set(&mut self, value: T, id: &ProfileId) {
        self.value = value;
        self.origin = Some(id.clone());
    }
}

fn replace_list<T: Clone + Ord>(
    dst: &mut Sourced<Vec<T>>,
    src: Option<&Vec<T>>,
    id: &ProfileId,
    field: &str,
) -> Result<(), StructureError> {
    if let Some(list) = src {
        let at = || format!("profiles.{}.{field}", id.as_str());
        if list.len() > 32 {
            return Err(StructureError::limit(at()));
        }
        if list.iter().collect::<BTreeSet<_>>().len() != list.len() {
            return Err(StructureError::new(ErrorCode::Duplicate, at()));
        }
        dst.set(list.clone(), id);
    }
    Ok(())
}

fn overlay(
    p: &mut ResolvedProfile,
    id: &ProfileId,
    d: &ProfileDef,
    doc: &Document,
) -> Result<(), StructureError> {
    let at = |field: &str| format!("profiles.{}.{field}", id.as_str());
    p.normalize_audio_metadata = d.normalize_audio_metadata;
    replace_list(
        &mut p.audio_order,
        d.audio_order.as_ref(),
        id,
        "audio_order",
    )?;
    replace_list(
        &mut p.subtitle_order,
        d.subtitle_order.as_ref(),
        id,
        "subtitle_order",
    )?;
    replace_list(
        &mut p.coverage_variants,
        d.coverage_variants.as_ref(),
        id,
        "coverage_variants",
    )?;
    replace_list(
        &mut p.outside_subtitle_review,
        d.outside_subtitle_review.as_ref(),
        id,
        "outside_subtitle_review",
    )?;
    replace_list(&mut p.rules, d.rules.as_ref(), id, "rules")?;
    for tag in &p.outside_subtitle_review.value {
        if p.subtitle_order
            .value
            .iter()
            .any(|t| t.base() == tag.as_str())
        {
            return Err(StructureError::new(
                ErrorCode::ReviewConflict,
                at("outside_subtitle_review"),
            ));
        }
    }
    if p.rules.value.iter().any(|r| !doc.rules.contains_key(r)) {
        return Err(StructureError::new(
            ErrorCode::UnknownReference,
            at("rules"),
        ));
    }
    if let Some(v) = d.reorder_audio {
        p.reorder_audio.set(v, id);
    }
    if let Some(v) = &d.video {
        if let super::VideoPreference::EncodeIfNeeded { skip_codecs, .. } = v
            && skip_codecs.iter().collect::<BTreeSet<_>>().len() != skip_codecs.len()
        {
            return Err(StructureError::new(
                ErrorCode::Duplicate,
                at("video.skip_codecs"),
            ));
        }
        p.video.set(v.clone(), id);
    }
    if let Some(v) = d.prefer_original_audio {
        p.prefer_original_audio.set(v, id);
    }
    for (dst, src, scope, field) in [
        (
            &mut p.audio_title,
            &d.audio_title,
            TitleScope::Audio,
            "audio_title",
        ),
        (
            &mut p.subtitle_title,
            &d.subtitle_title,
            TitleScope::Subtitle,
            "subtitle_title",
        ),
    ] {
        if let Some(v) = src {
            template_ref(&doc.templates, v, scope, at(field))?;
            dst.set(Some(v.clone()), id);
        }
    }
    Ok(())
}
