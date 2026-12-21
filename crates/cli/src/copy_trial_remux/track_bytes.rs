//! Use D2b's bounded mkvinfo positioned tree on the *same FD*. No EBML
//! decoder: the tool gives the start of each direct child and the next
//! sibling that ends the entry. Only the exact three-entry fixture dialect.
use super::*;

pub(super) type Entries = BTreeMap<TrackUid, Body>;
#[derive(Clone)]
pub(super) struct Body {
    number: u8,
    common: Vec<u8>,
    video: Option<Vec<u8>>,
}

struct Entry {
    start: Option<u64>,
    uid: Option<TrackUid>,
    video: Option<u64>,
}
impl Entry {
    fn finish(self, f: &File, end: u64, inv: &Inventory, out: &mut Entries) -> Option<()> {
        let uid = self.uid?;
        let start = self.start?;
        let len = usize::try_from(end.checked_sub(start)?).ok()?;
        if !(4..=4096).contains(&len) {
            return None;
        }
        let mut bytes = vec![0; len];
        f.read_exact_at(&mut bytes, start).ok()?;
        // First child must be the exact entire one-byte TrackNumber. Every
        // subsequent child's bytes (including UID and codec data) stay opaque.
        let [0xd7, 0x81, number, tail @ ..] = bytes.as_slice() else {
            return None;
        };
        let t = inv.tracks.iter().find(|t| t.uid == Some(uid))?;
        if t.mkvmerge.0.get("properties")?["number"].as_u64() != Some(u64::from(*number))
            || *number == 0
        {
            return None;
        }
        if tail.get(..3)? != [0x73, 0xc5, 0x87]
            || uid.0.get().to_be_bytes()[0] != 0
            || tail.get(3..10)? != &uid.0.get().to_be_bytes()[1..]
        {
            return None;
        }
        let (common, video) = if let Some(pos) = self.video {
            let rel = usize::try_from(pos.checked_sub(start.checked_add(3)?)?).ok()?;
            (tail.get(..rel)?, Some(tail.get(rel..)?.to_owned()))
        } else {
            (tail, None)
        };
        out.insert(
            uid,
            Body {
                number: *number,
                common: common.to_owned(),
                video,
            },
        )
        .is_none()
        .then_some(())
    }
}

fn pos(line: &str) -> Option<u64> {
    line.rsplit_once(" at ")?.1.parse().ok()
}

pub(super) fn observe(text: &str, f: &File, inv: &Inventory) -> Option<Entries> {
    let mut sections = 0;
    let mut inside = false;
    let mut entry: Option<Entry> = None;
    let mut out = Entries::new();
    for line in text.lines() {
        if inside
            && (line.starts_with("|+ ") || line.starts_with("| + ") || line.starts_with("+ "))
            && let Some(e) = entry.take()
        {
            e.finish(f, pos(line)?, inv, &mut out)?;
        }
        if line.starts_with("|+ ") || line.starts_with("+ ") {
            inside = line.starts_with("|+ Tracks at ");
            if inside {
                sections += 1;
            }
        } else if inside && line.starts_with("| + ") {
            if !line.starts_with("| + Track at ") || out.len() >= 3 {
                return None;
            }
            entry = Some(Entry {
                start: None,
                uid: None,
                video: None,
            });
        } else if inside {
            let e = entry.as_mut()?;
            if e.start.is_none() {
                if !line.starts_with("|  + Track number: ") {
                    return None;
                }
                e.start = Some(pos(line)?);
            } else if line.starts_with("|  + Track number: ") {
                return None;
            }
            if e.video.is_some() && line.starts_with("|  + ") {
                return None;
            }
            if line.starts_with("|  + Video track at ") {
                e.video = Some(pos(line)?);
            }
            if let Some(tail) = line.strip_prefix("|  + Track UID: ") {
                if pos(line)? != e.start?.checked_add(3)? {
                    return None;
                }
                let (value, _) = tail.rsplit_once(" at ")?;
                if e.uid.replace(TrackUid(value.parse().ok()?)).is_some() {
                    return None;
                }
            }
        }
    }
    (sections == 1 && entry.is_none() && out.len() == 3 && inv.tracks.len() == 3).then_some(out)
}

// Entire positioned Video master. Both unsigned display dimensions are 16;
// the output represents each in four octets, not one. Pixel dimensions and
// all other bytes/values are accounted for. No arbitrary normalization.
const VIDEO_IN: &[u8] = &[
    0xe0, 0x8e, 0xb0, 0x81, 16, 0xba, 0x81, 16, 0x54, 0xb0, 0x81, 16, 0x54, 0xba, 0x81, 16,
];
const VIDEO_OUT: &[u8] = &[
    0xe0, 0x94, 0xb0, 0x81, 16, 0xba, 0x81, 16, 0x54, 0xb0, 0x84, 0, 0, 0, 16, 0x54, 0xba, 0x84, 0,
    0, 0, 16,
];

pub(super) fn wrong_dimension_rejected(a: &Entries, b: &Entries) -> bool {
    let mut different = b.clone();
    let video = different.get_mut(&VID).unwrap().video.as_mut().unwrap();
    *video.last_mut().unwrap() = 17;
    !check(a, &different)
}

pub(super) fn check(a: &Entries, b: &Entries) -> bool {
    if a.len() != 3 || b.len() != 3 {
        return false;
    }
    [(EN, 1, 3), (VID, 2, 2), (ES, 3, 1)]
        .into_iter()
        .all(|(uid, i, j)| {
            let (Some(left), Some(right)) = (a.get(&uid), b.get(&uid)) else {
                return false;
            };
            if (left.number, right.number) != (i, j)
                || left.common.is_empty()
                || left.common != right.common
            {
                return false;
            }
            match (uid, left.video.as_deref(), right.video.as_deref()) {
                (VID, Some(src), Some(dst)) => src == VIDEO_IN && dst == VIDEO_OUT,
                (EN | ES, None, None) => true,
                _ => false,
            }
        })
}
