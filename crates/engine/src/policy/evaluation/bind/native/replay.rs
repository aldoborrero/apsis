//! Bounded counterfactual, never an observed output. Re-enter the actual inventory,
//! physical projection and policy binder with only the pending fields substituted.
use super::{BoundFacts, Capture, TrackObservation, bind_for_policy};
use crate::media::{execution::AudioMetadataTarget, inventory, model::TrackUid};
use serde_json::Value;

pub(crate) struct Replay {
    mkv: String,
    ff: String,
    physical: TrackObservation,
    uid: TrackUid,
    global_index: u32,
}

impl Replay {
    pub(super) fn new(
        mkv: Capture<'_>,
        ff: Capture<'_>,
        physical: &TrackObservation,
        uid: TrackUid,
        global_index: u32,
    ) -> Self {
        Self {
            mkv: mkv.json.into(),
            ff: ff.json.into(),
            physical: physical.clone(),
            uid,
            global_index,
        }
    }

    fn rebind(&self, t: &AudioMetadataTarget) -> Option<BoundFacts> {
        if self.uid != t.uid {
            return None;
        }
        let mut obs = self.physical.clone();
        let f = &mut obs.entries.get_mut(&t.uid)?.fields;
        if f.language.as_ref() != Some(&t.language.bibliographic) || f.language_bcp47.is_some() {
            return None;
        }
        f.name = Some(t.name.clone());
        f.language_bcp47 = Some(t.language.bcp47.clone());

        // Locate each tool's row by the previously bound address, not by position.
        // Originals passed the inventory parser (including duplicate-member checks).
        let mut mk: Value = serde_json::from_str(&self.mkv).ok()?;
        let mut ff: Value = serde_json::from_str(&self.ff).ok()?;
        let props = mk["tracks"]
            .as_array_mut()?
            .iter_mut()
            .find(|r| inventory::uid(r["properties"].get("uid")) == Some(t.uid))?
            .get_mut("properties")?
            .as_object_mut()?;
        props.insert("track_name".into(), Value::String(t.name.clone()));
        props.insert(
            "language_ietf".into(),
            Value::String(t.language.bcp47.clone()),
        );
        let tags = ff["streams"]
            .as_array_mut()?
            .iter_mut()
            .find(|r| r["index"].as_u64() == Some(u64::from(self.global_index)))?
            .get_mut("tags")?
            .as_object_mut()?;
        let key = tags
            .keys()
            .find(|k| k.eq_ignore_ascii_case("title"))
            .cloned()
            .unwrap_or_else(|| "title".into());
        tags.insert(key, Value::String(t.name.clone()));
        let (m, f) = (mk.to_string(), ff.to_string());
        bind_for_policy(
            Capture {
                source: &obs.source,
                json: &m,
            },
            Capture {
                source: &obs.source,
                json: &f,
            },
            &obs,
            false,
        )
        .ok()
    }
}

impl BoundFacts {
    pub(crate) fn counterfactual(&self, target: &AudioMetadataTarget) -> Option<Self> {
        self.replay.as_ref()?.rebind(target)
    }
}
