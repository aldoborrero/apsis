//! Index only proven, uncontested addresses within a single observation.
use super::model::{Blocker, BlockerCode, Inventory, Mapping, Stream, TrackKind, TrackUid};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
fn is_cover(stream: &Stream) -> bool {
    stream.kind == TrackKind::Video
        && stream
            .ffprobe
            .0
            .get("disposition")
            .and_then(|d| d.get("attached_pic"))
            .and_then(Value::as_u64)
            == Some(1)
}
/// A repeated key remains present, but has no addressable row.
fn index<K: Ord>(keys: impl Iterator<Item = Option<K>>) -> BTreeMap<K, Option<usize>> {
    let mut result = BTreeMap::new();
    for (row, key) in keys.enumerate() {
        if let Some(key) = key {
            result
                .entry(key)
                .and_modify(|v| *v = None)
                .or_insert(Some(row));
        }
    }
    result
}

pub(crate) struct Bindings<'a> {
    pub(crate) tracks: BTreeMap<TrackUid, Option<usize>>,
    pub(crate) streams: BTreeMap<TrackUid, &'a Stream>,
    pub(crate) unattributed: Vec<&'a Stream>,
    pub(crate) has_anonymous_tracks: bool,
}

impl<'a> Bindings<'a> {
    // Don't infer a mapping here. Check that the supplied keys/selectors are
    // usable before indexing even if the caller supplied an incomplete blocker list.
    pub(crate) fn new(inv: &'a Inventory, blockers: &mut Vec<Blocker>) -> Self {
        Self::inspect(inv, |code, uid, field| {
            blockers.push(Blocker {
                code,
                uid,
                field: field.into(),
            });
        })
    }

    pub(crate) fn inspect(
        inv: &'a Inventory,
        mut block: impl FnMut(BlockerCode, Option<TrackUid>, &'static str),
    ) -> Self {
        let tracks = index(inv.tracks.iter().map(|t| t.uid));
        let local_ids = index(inv.tracks.iter().map(|t| t.mkvmerge_id));
        let indices = index(inv.streams.iter().map(|s| s.global_index));
        let mut claimed = BTreeSet::new();
        let mut disputed = BTreeSet::new();
        for track in &inv.tracks {
            match &track.mapping {
                Mapping::Unique { global_index, .. } => {
                    if !claimed.insert(*global_index) {
                        disputed.insert(*global_index);
                    }
                }
                Mapping::Ambiguous { global_indices } => disputed.extend(global_indices),
                _ => {}
            }
        }
        let mut unattributed = Vec::new();
        let mut streams = BTreeMap::new();
        let mut used = BTreeSet::new();
        for track in &inv.tracks {
            let uid = track.uid.filter(|k| tracks[k].is_some());
            if uid.is_none() {
                block(BlockerCode::InvalidIdentity, None, "tracks.uid");
            }
            let id_ok = track.mkvmerge_id.is_some_and(|k| local_ids[&k].is_some());
            if !id_ok {
                block(BlockerCode::InvalidIdentity, uid, "tracks.mkvmerge_id");
            }
            let row = match track.mapping {
                Mapping::Unique { global_index, .. } if !disputed.contains(&global_index) => {
                    indices.get(&global_index).copied().flatten().filter(|&i| {
                        inv.streams[i].kind == track.kind && !is_cover(&inv.streams[i])
                    })
                }
                _ => None,
            };
            if row.is_none() {
                block(BlockerCode::UnprovenMapping, uid, "tracks.mapping");
            }
            if let (Some(k), Some(i), true) = (uid, row, id_ok) {
                used.insert(i);
                streams.insert(k, &inv.streams[i]);
            }
        }
        for (i, stream) in inv.streams.iter().enumerate() {
            if stream.global_index.is_none_or(|k| indices[&k].is_none()) {
                block(BlockerCode::InvalidIdentity, None, "streams.global_index");
            }
            if !used.contains(&i) {
                unattributed.push(stream);
            }
            if !used.contains(&i) && stream.kind != TrackKind::Attachment && !is_cover(stream) {
                block(BlockerCode::UnprovenMapping, None, "streams");
            }
        }
        Self {
            tracks,
            streams,
            unattributed,
            has_anonymous_tracks: inv.tracks.iter().any(|t| t.uid.is_none()),
        }
    }
}
