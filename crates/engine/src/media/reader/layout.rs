//! Optional trial observations during the existing 008 walk. Only retain
//! metadata ranges. Never follow offsets or retain a row per cluster.
use super::{
    NotProven::UnsupportedLayout,
    Result, TrackUid, View,
    ebml::{CRC, Elem, IETF, INFO, ISO, NAME, SEEK_HEAD, TRACKS, VOID, elements, one, uint},
};
use std::{collections::BTreeMap, ops::Range};

#[derive(Default)]
pub(in crate::media) struct Layout {
    pub(in crate::media) padding: Vec<Range<usize>>,
    pub(in crate::media) positions: BTreeMap<u32, (usize, Range<usize>)>,
    pub(in crate::media) fields: BTreeMap<(TrackUid, u32), Range<usize>>,
    targets: BTreeMap<u32, usize>,
    // Do not move an opaque Cluster across padding: it might contain Position.
    pub(in crate::media) padding_by_gap: BTreeMap<usize, usize>,
}
fn payload(e: Elem<'_>) -> Range<usize> {
    let start = e.data.start();
    start..start + e.data.len()
}
impl Layout {
    pub(super) fn observe(
        &mut self,
        segment: View<'_>,
        e: Elem<'_>,
        clusters: usize,
    ) -> Result<()> {
        match e.id {
            VOID => {
                let range = segment.start() + e.pos..payload(e).end;
                *self.padding_by_gap.entry(clusters).or_default() += range.len();
                self.padding.push(range);
            }
            INFO | TRACKS => {
                self.targets.insert(e.id, e.pos);
            }
            // No checksum repair or proof for opaque Cue references.
            CRC | 0x1c53_bb6b => return Err(UnsupportedLayout),
            SEEK_HEAD => {
                let seeks = elements(e.data)?;
                if seeks.is_empty() {
                    return Err(UnsupportedLayout);
                }
                for seek in seeks {
                    if seek.id != 0x4dbb {
                        return Err(UnsupportedLayout);
                    }
                    let pair = elements(seek.data)?;
                    let id = one(&pair, 0x53ab)?;
                    let pos = one(&pair, 0x53ac)?;
                    if pair.len() != 2 || id.data.len() != 4 {
                        return Err(UnsupportedLayout);
                    }
                    let target = u32::try_from(uint(id.data)?).map_err(|_| UnsupportedLayout)?;
                    let offset = usize::try_from(uint(pos.data)?).map_err(|_| UnsupportedLayout)?;
                    if !matches!(target, INFO | TRACKS)
                        || self
                            .positions
                            .insert(target, (offset, payload(pos)))
                            .is_some()
                    {
                        return Err(UnsupportedLayout);
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }
    pub(super) fn field(&mut self, uid: TrackUid, e: Elem<'_>) -> Result<()> {
        if e.id == CRC {
            return Err(UnsupportedLayout);
        }
        if matches!(e.id, NAME | ISO | IETF | 0x55aa) {
            self.fields.insert((uid, e.id), payload(e));
        }
        Ok(())
    }
    pub(in crate::media) fn unresolved(&self) -> Option<u32> {
        self.positions
            .iter()
            .find_map(|(&id, (pos, _))| (self.targets.get(&id) != Some(pos)).then_some(id))
    }
}
