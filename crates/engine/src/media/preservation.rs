//! Pure metadata comparison. No result authorizes a write.
use super::{
    bindings::Bindings,
    inventory::{index_groups, kind},
    model::{
        BlockerCode, Change, Comparison, Cutoff, DiffState, Difference, Inventory, Manifest,
        Mapping, Part, Side, Subject,
    },
};
use serde_json::{Map, Value};

#[cfg(unix)]
pub mod trial;

pub const DEPTH: usize = 64;
pub const NODES: usize = 100_000;
pub const DIFFERENCES: usize = 1024;
pub const BYTES: usize = 256 * 1024;
type Result<T> = std::result::Result<T, Cutoff>;

// Charge each input node once before building indexes or using slice equality.
// This also bounds one-sided, equal and unaddressable subtrees.
struct Work(usize);
impl Work {
    fn charge(&mut self, n: usize) -> Result<()> {
        self.0 = self.0.checked_sub(n).ok_or(Cutoff::Nodes)?;
        Ok(())
    }
    fn tree<'a>(&mut self, values: impl Iterator<Item = &'a Value>, depth: usize) -> Result<()> {
        for value in values {
            if depth > DEPTH {
                return Err(Cutoff::Depth);
            }
            self.charge(1)?;
            match value {
                Value::Object(o) => self.tree(o.values(), depth + 1)?,
                Value::Array(a) => self.tree(a.iter(), depth + 1)?,
                _ => {}
            }
        }
        Ok(())
    }
    fn check(&mut self, i: &Inventory) -> Result<()> {
        self.charge(2)?;
        self.charge(i.tracks.len())?;
        self.charge(i.streams.len())?;
        self.charge(i.blockers.len())?;
        for t in &i.tracks {
            if let Mapping::Ambiguous { global_indices } = &t.mapping {
                self.charge(global_indices.len())?;
            }
        }
        for m in [&i.mkvmerge, &i.ffprobe]
            .into_iter()
            .chain(i.tracks.iter().map(|t| &t.mkvmerge))
            .chain(i.streams.iter().map(|s| &s.ffprobe))
        {
            self.tree(m.0.values(), 1)?;
        }
        Ok(())
    }
}
struct Report<'a> {
    out: Comparison<'a>,
    bytes: usize,
    path: Vec<Part<'a>>,
}
impl<'a> Report<'a> {
    fn retain(&mut self, n: usize) -> Result<()> {
        self.bytes = self.bytes.checked_sub(n).ok_or(Cutoff::Bytes)?;
        Ok(())
    }
    fn bindings(&mut self, i: &'a Inventory, side: Side) -> Result<Bindings<'a>> {
        for b in &i.blockers {
            self.retain(b.field.len())?;
            self.out.blockers.push((side, b.code, b.uid, &b.field));
        }
        let mut status = Ok(());
        let mut block = |code, uid, field: &'static str| {
            if status.is_ok() {
                status = self.retain(field.len());
                if status.is_ok() {
                    self.out.blockers.push((side, code, uid, field));
                }
            }
        };
        if i.tracks.is_empty() || i.streams.is_empty() {
            block(BlockerCode::MissingEvidence, None, "rows");
        }
        let groups = index_groups(&i.streams);
        let mut view = Bindings::inspect(i, &mut block);
        for t in &i.tracks {
            let Some(uid) = t.uid else { continue };
            let Some(s) = view.streams.get(&uid) else {
                continue;
            };
            let ty = s.ffprobe.0.get("codec_type");
            let rank = groups
                .as_ref()
                .and_then(|g| g.get(ty?.as_str()?))
                .and_then(|indices| indices.binary_search(&s.global_index?).ok());
            let raw = &t.mkvmerge.0;
            let valid_rank = matches!(t.mapping, Mapping::Unique { type_index, .. } if usize::try_from(type_index).ok() == rank);
            if !valid_rank
                || kind(ty, false) != s.kind
                || kind(raw.get("type"), true) != t.kind
                || raw.get("id").and_then(Value::as_u64) != t.mkvmerge_id.map(u64::from)
                || super::inventory::uid(raw.get("properties").and_then(|p| p.get("uid")))
                    != Some(uid)
                || s.ffprobe.0.get("index").and_then(Value::as_u64) != s.global_index.map(u64::from)
            {
                block(BlockerCode::Conflict, Some(uid), "selector");
                view.streams.remove(&uid);
            }
        }
        status?;
        Ok(view)
    }
    fn record(
        &mut self,
        subject: Subject,
        change: Change,
        old: Option<&'a Value>,
        new: Option<&'a Value>,
    ) -> Result<()> {
        if self.out.differences.len() == DIFFERENCES {
            return Err(Cutoff::Differences);
        }
        for i in 0..self.path.len() {
            self.retain(match self.path[i] {
                Part::Field(k) => k.len(),
                Part::Index(_) => 8,
            })?;
        }
        self.out.differences.push(Difference {
            subject,
            path: self.path.clone(),
            change,
            old,
            new,
        });
        Ok(())
    }
    fn object(
        &mut self,
        subject: Subject,
        a: &'a Map<String, Value>,
        b: &'a Map<String, Value>,
    ) -> Result<()> {
        for k in a.keys().chain(b.keys().filter(|k| !a.contains_key(*k))) {
            if matches!(
                (subject, self.path.as_slice(), k.as_str()),
                (Subject::Mkvmerge, [], "file_name")
                    | (Subject::Ffprobe, [Part::Field("format")], "filename")
            ) {
                continue;
            }
            self.child(subject, Part::Field(k), a.get(k), b.get(k))?;
        }
        Ok(())
    }
    fn child(
        &mut self,
        subject: Subject,
        component: Part<'a>,
        before: Option<&'a Value>,
        after: Option<&'a Value>,
    ) -> Result<()> {
        self.path.push(component);
        match (before, after) {
            (Some(Value::Object(x)), Some(Value::Object(y))) => self.object(subject, x, y)?,
            (Some(Value::Array(x)), Some(Value::Array(y))) => {
                for i in 0..x.len().max(y.len()) {
                    self.child(subject, Part::Index(i), x.get(i), y.get(i))?;
                }
            }
            (None, Some(_)) => self.record(subject, Change::Added, before, after)?,
            (Some(_), None) => self.record(subject, Change::Removed, before, after)?,
            _ if before != after => self.record(subject, Change::Changed, before, after)?,
            _ => {}
        }
        self.path.pop();
        Ok(())
    }
    fn run(&mut self, before: &'a Inventory, after: &'a Inventory) -> Result<()> {
        let mut work = Work(NODES);
        work.check(before)?;
        work.check(after)?;
        let left = self.bindings(before, Side::Before)?;
        let right = self.bindings(after, Side::After)?;
        self.object(Subject::Mkvmerge, &before.mkvmerge.0, &after.mkvmerge.0)?;
        self.object(Subject::Ffprobe, &before.ffprobe.0, &after.ffprobe.0)?;
        let common = |uid: &_| {
            matches!(
                (left.tracks.get(uid), right.tracks.get(uid)),
                (Some(Some(_)), Some(Some(_)))
            )
        };
        if before
            .tracks
            .iter()
            .filter_map(|t| t.uid)
            .filter(common)
            .ne(after.tracks.iter().filter_map(|t| t.uid).filter(common))
        {
            self.record(Subject::TrackOrder, Change::Changed, None, None)?;
        }
        if before
            .streams
            .iter()
            .map(|s| s.global_index)
            .ne(after.streams.iter().map(|s| s.global_index))
        {
            self.record(Subject::StreamOrder, Change::Changed, None, None)?;
        }
        if left.unattributed != right.unattributed {
            self.record(Subject::Unattributed, Change::Changed, None, None)?;
        }
        for &uid in left
            .tracks
            .keys()
            .chain(right.tracks.keys().filter(|k| !left.tracks.contains_key(k)))
        {
            let subject = Subject::Track(uid);
            match (left.tracks.get(&uid), right.tracks.get(&uid)) {
                (Some(Some(i)), Some(Some(j))) => {
                    let (old, new) = (&before.tracks[*i], &after.tracks[*j]);
                    if (old.kind, old.mkvmerge_id, &old.mapping)
                        != (new.kind, new.mkvmerge_id, &new.mapping)
                    {
                        self.record(Subject::Selector(uid), Change::Changed, None, None)?;
                    }
                    self.object(subject, &old.mkvmerge.0, &new.mkvmerge.0)?;
                    if let (Some(s), Some(t)) = (left.streams.get(&uid), right.streams.get(&uid)) {
                        self.object(Subject::Stream(uid), &s.ffprobe.0, &t.ffprobe.0)?;
                    }
                }
                (Some(Some(_)), None) if !right.has_anonymous_tracks => {
                    self.record(subject, Change::Removed, None, None)?;
                }
                (None, Some(Some(_))) if !left.has_anonymous_tracks => {
                    self.record(subject, Change::Added, None, None)?;
                }
                _ => {}
            }
        }
        Ok(())
    }
}
/// An empty difference list is not proof; check state, cutoff and manifest gaps.
#[must_use]
pub fn compare<'a>(a: &'a Inventory, b: &'a Inventory) -> Comparison<'a> {
    let mut r = Report {
        out: Comparison {
            before: Manifest { inventory: a },
            after: Manifest { inventory: b },
            differences: vec![],
            state: DiffState::Indeterminate,
            truncated: false,
            cutoff: None,
            blockers: vec![],
        },
        bytes: BYTES,
        path: vec![],
    };
    if let Err(limit) = r.run(a, b) {
        r.out.cutoff = Some(limit);
        r.out.truncated = true;
    } else if r.out.blockers.is_empty() {
        r.out.state = if r.out.differences.is_empty() {
            DiffState::NoObservedDifference
        } else {
            DiffState::Different
        };
    }
    r.out
}
