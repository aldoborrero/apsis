use super::Policy;
use crate::{
    Profile,
    media::{
        bindings::Bindings,
        languages::bound_languages,
        model::{
            EvidenceState, Inventory, LanguageReport, Manifest, ProofGap, Role, TrackKind,
            TrackLanguage, TrackUid,
        },
        reader::{PhysicalTrack, TrackObservation},
    },
    plan::requires_codec_change,
};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Serialize)]
pub struct Report<'a> {
    policy: &'a Policy,
    inventory: &'a Inventory,
    languages: LanguageReport,
    physical: BTreeMap<TrackUid, &'a PhysicalTrack>,
    manifest_gaps: [ProofGap; 5],
    advice: Advice,
}
#[derive(Serialize, Default)]
#[serde(rename_all = "snake_case")]
enum Status {
    #[default]
    Blocked,
    Review,
    Assessed,
}
#[derive(Serialize, PartialEq, Eq, PartialOrd, Ord, Copy, Clone)]
#[serde(rename_all = "snake_case")]
enum Operation {
    Noop,
    Metadata,
    Remux,
    Transcode,
}
#[derive(Serialize)]
struct Finding {
    uid: Option<TrackUid>,
    code: &'static str,
}
#[derive(Serialize)]
struct Target {
    uid: TrackUid,
    title: String,
    language_ietf: Option<String>,
}
#[derive(Serialize, Default)]
struct Advice {
    status: Status,
    operation: Option<Operation>,
    blocker: Option<&'static str>,
    priority: Vec<String>,
    rule: Option<usize>,
    ranking: Vec<TrackUid>,
    reasons: Vec<Finding>,
    reviews: Vec<Finding>,
    targets: Vec<Target>,
}
impl Advice {
    fn blocked(code: &'static str) -> Self {
        Self {
            blocker: Some(code),
            ..Self::default()
        }
    }
    fn review(&mut self, uid: Option<TrackUid>, code: &'static str) {
        self.reviews.push(Finding { uid, code });
    }
    fn suggest(&mut self, op: Operation, uid: Option<TrackUid>, code: &'static str) {
        self.operation = self.operation.max(Some(op));
        self.reasons.push(Finding { uid, code });
    }
    fn finish(&mut self) {
        self.status = if self.reviews.is_empty() {
            self.operation.get_or_insert(Operation::Noop);
            Status::Assessed
        } else {
            Status::Review
        };
    }
}

impl Policy {
    /// Explain a single pinned inventory. Recompute language evidence rather than
    /// trusting a report or proposed targets supplied by the caller.
    /// # Errors
    /// Missing physical inspection (unless already blocked), or failed evaluation.
    pub fn explain<'a>(
        &'a self,
        inventory: &'a Inventory,
        observation: Option<&'a TrackObservation>,
    ) -> Result<Report<'a>, &'static str> {
        let (languages, bindings) = bound_languages(inventory);
        let mut physical = BTreeMap::new();
        let advice = if languages.blockers.is_empty() {
            let obs = observation.ok_or("inspection_required")?;
            if !obs.matches_inventory(inventory)
                || obs
                    .order()
                    .iter()
                    .copied()
                    .map(Some)
                    .ne(inventory.tracks.iter().map(|t| t.uid))
            {
                Advice::blocked("physical_identity")
            } else {
                physical = obs
                    .entries()
                    .iter()
                    .map(|(&uid, e)| (uid, &e.fields))
                    .collect();
                let (profile, rule) = self.effective(inventory.source.size)?;
                self.decide(inventory, &bindings, &languages, obs, &profile, rule)
                    .unwrap_or_else(Advice::blocked)
            }
        } else {
            Advice::blocked("inventory")
        };
        Ok(Report {
            policy: self,
            inventory,
            languages,
            physical,
            manifest_gaps: Manifest { inventory }.gaps(),
            advice,
        })
    }

    fn decide(
        &self,
        inventory: &Inventory,
        bindings: &Bindings<'_>,
        labels: &LanguageReport,
        obs: &TrackObservation,
        profile: &Profile,
        rule: Option<usize>,
    ) -> Result<Advice, &'static str> {
        let mut advice = Advice {
            priority: profile.audio.priority.clone(),
            rule,
            ..Advice::default()
        };
        let mut audio = Vec::new();
        for &uid in obs.order() {
            let stream = bindings.streams.get(&uid).ok_or("mapping")?;
            let fields = &obs.entries()[&uid].fields;
            let raw = &stream.ffprobe.0;
            let codec = raw
                .get("codec_name")
                .and_then(serde_json::Value::as_str)
                .ok_or("codec")?;
            match stream.kind {
                TrackKind::Video => {
                    if requires_codec_change(codec, profile) {
                        advice.suggest(Operation::Transcode, Some(uid), "video_codec");
                    }
                }
                TrackKind::Audio | TrackKind::Subtitle => {
                    let label = labels.by_uid.get(&uid).ok_or("missing_evidence")?;
                    let title = raw
                        .get("tags")
                        .and_then(|v| v.get("title"))
                        .and_then(serde_json::Value::as_str);
                    let index = bindings.tracks[&uid].ok_or("mapping")?;
                    let props = inventory.tracks[index]
                        .mkvmerge
                        .0
                        .get("properties")
                        .ok_or("mapping")?;
                    if fields.name.as_deref() != title
                        || fields.name.as_deref()
                            != props.get("track_name").and_then(serde_json::Value::as_str)
                        || fields
                            .original
                            .is_some_and(|flag| flag != label.flag_roles.contains(&Role::Original))
                        || fields.language_bcp47 != label.ietf
                        || (fields.language.is_some() && fields.language != label.iso639)
                    {
                        return Err("physical_metadata");
                    }
                    let base = verified_language(label, fields);
                    if label.state != EvidenceState::Consistent || base.is_none() {
                        advice.review(Some(uid), "unverified_language_or_role");
                    }
                    if stream.kind == TrackKind::Audio {
                        audio.push((uid, base, fields.original));
                        if let Some(base) = base
                            && label.state == EvidenceState::Consistent
                        {
                            self.title(&mut advice, uid, base, fields, label, codec);
                        }
                    }
                }
                _ => return Err("unsupported_track"),
            }
        }
        self.rank(&mut advice, &mut audio);
        advice.finish();
        Ok(advice)
    }

    fn rank(&self, advice: &mut Advice, audio: &mut [(TrackUid, Option<&str>, Option<bool>)]) {
        if audio.is_empty() {
            advice.review(None, "missing_audio");
        }
        let claims = audio
            .iter()
            .filter(|(_, _, flag)| *flag == Some(true))
            .count();
        if claims > 1 {
            advice.review(None, "conflicting_originals");
        }
        let original = if self.prefer_original.value {
            let mut candidates = audio
                .iter()
                .filter(|(_, lang, flag)| lang.is_some() && *flag == Some(true));
            match (candidates.next(), candidates.next()) {
                (Some((uid, _, _)), None)
                    if claims == 1 && audio.iter().all(|(_, _, flag)| flag.is_some()) =>
                {
                    Some(*uid)
                }
                _ => {
                    advice.review(None, "unverified_original");
                    None
                }
            }
        } else {
            None
        };
        let order: Vec<_> = audio.iter().map(|r| r.0).collect();
        audio.sort_by_key(|(uid, lang, _)| {
            (
                Some(*uid) != original,
                lang.and_then(|base| advice.priority.iter().position(|v| v == base))
                    .unwrap_or(usize::MAX),
            )
        });
        advice.ranking = audio.iter().map(|r| r.0).collect();
        if advice.ranking != order {
            advice.suggest(Operation::Remux, None, "audio_order");
        }
    }

    fn title(
        &self,
        advice: &mut Advice,
        uid: TrackUid,
        base: &str,
        fields: &PhysicalTrack,
        label: &TrackLanguage,
        codec: &str,
    ) {
        let Some(name) = fields.name.as_deref() else {
            return;
        };
        if !name.eq_ignore_ascii_case(codec) {
            return;
        }
        if fields.enabled == Some(false)
            || [
                fields.commentary,
                fields.hearing_impaired,
                fields.visual_impaired,
                fields.text_descriptions,
                fields.forced,
            ]
            .contains(&Some(true))
            || label.flag_roles.iter().any(|r| *r != Role::Original)
            || !label.title_roles.is_empty()
        {
            advice.review(Some(uid), "protected_audio");
            return;
        }
        let title = match base {
            "ja" => "Japanese",
            "es" => "Spanish",
            "en" => "English",
            _ => {
                advice.review(Some(uid), "unknown_title");
                return;
            }
        };
        let language_ietf = (self.joint.value
            && fields.language_bcp47.is_none()
            && fields.language.is_some()
            && fields.language == label.probe_language)
            .then(|| base.to_owned());
        if language_ietf.is_some() {
            advice.suggest(Operation::Metadata, Some(uid), "missing_modern_language");
        }
        advice.targets.push(Target {
            uid,
            title: title.to_owned(),
            language_ietf,
        });
        advice.suggest(Operation::Metadata, Some(uid), "technical_audio_title");
    }
}

fn verified_language<'a>(label: &'a TrackLanguage, fields: &PhysicalTrack) -> Option<&'a str> {
    // A region gap can still establish a base rank, never a retag.
    if fields.text_padded
        || fields.language_empty_element
        || (fields.language.is_none() && fields.language_bcp47.is_none())
        || label.probe_language.is_none()
        || label.reasons.iter().any(|r| r != "region_unconfirmed")
    {
        return None;
    }
    label.language.as_deref()
}
