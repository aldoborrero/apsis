// Lab-only sibling of the pinned EBML module. Do not copy this into the CLI.
use super::ebml::{CLUSTER, CRC, Elem, INFO, SEEK_HEAD, TRACKS, VOID, vint_width};
use super::range::View;
use super::{NotProven, NotProven::UnsupportedLayout, Result};

#[derive(Default)]
struct Budget {
    children: usize,
    clusters: usize,
    metadata: usize,
    bytes: usize,
}

impl Budget {
    fn start(&mut self) -> Result<()> {
        if self.children >= 65_536 {
            return Err(NotProven::TotalLimit);
        }
        self.children += 1;
        Ok(())
    }

    fn charge(&mut self, id: u32) -> Result<()> {
        let (counter, max, error) = if id == CLUSTER {
            (&mut self.clusters, 64_000, NotProven::ClusterLimit)
        } else {
            (&mut self.metadata, 4096, NotProven::MetadataLimit)
        };
        if *counter >= max {
            return Err(error);
        }
        *counter += 1;
        Ok(())
    }

    fn read<'a>(&mut self, view: View<'a>, buf: &mut [u8]) -> Result<View<'a>> {
        let (field, rest) = view.split(buf.len())?;
        if buf.len() > 720_896 - self.bytes {
            return Err(NotProven::HeaderByteLimit);
        }
        self.bytes += buf.len();
        field.peek(buf)?;
        Ok(rest)
    }
}

// A size byte is mandatory after every ID. Only those bytes can be combined
// without speculating about either the size's width or the payload.
fn next<'a>(view: View<'a>, budget: &mut Budget, pos: usize) -> Result<(Elem<'a>, View<'a>)> {
    budget.start()?;
    let mut header = [0_u8; 12];
    let rest = budget.read(view, &mut header[..1])?;
    let id_len = vint_width(header[0], true)?;
    let rest = if cfg!(split_reads) && id_len > 1 {
        let rest = budget.read(rest, &mut header[1..id_len])?;
        budget.read(rest, &mut header[id_len..=id_len])?
    } else {
        budget.read(rest, &mut header[1..=id_len])?
    };
    let width = vint_width(header[id_len], false)?;
    let end = id_len + width;
    let rest = if width > 1 {
        budget.read(rest, &mut header[id_len + 1..end])?
    } else {
        rest
    };
    let id = header[..id_len]
        .iter()
        .fold(0u32, |v, b| (v << 8) | u32::from(*b));
    let mask = (1_u64 << (7 * width)) - 1;
    let size = header[id_len..end]
        .iter()
        .fold(0u64, |v, b| (v << 8) | u64::from(*b))
        & mask;
    if size == mask {
        return Err(UnsupportedLayout);
    }
    let (data, tail) = rest.split(usize::try_from(size).map_err(|_| UnsupportedLayout)?)?;
    budget.charge(id)?;
    let raw = view.split(view.len() - tail.len())?.0;
    Ok((Elem { pos, id, raw, data }, tail))
}

pub(super) fn tracks_element(segment: View<'_>) -> Result<Elem<'_>> {
    let mut budget = Budget::default();
    let mut seen = [false; 5];
    let mut heads = 0;
    let mut tracks = None;
    let mut rest = segment;
    while rest.len() != 0 {
        let (e, tail) = next(rest, &mut budget, segment.len() - rest.len())?;
        rest = tail;
        match e.id {
            SEEK_HEAD if heads < 2 => heads += 1,
            CLUSTER | VOID | 0x1254_c367 => (),
            CRC if e.pos == 0 && e.data.len() == 4 => (),
            id => {
                let slot = [INFO, TRACKS, 0x1941_a469, 0x1043_a770, 0x1c53_bb6b]
                    .iter()
                    .position(|&i| i == id)
                    .ok_or(UnsupportedLayout)?;
                if seen[slot] {
                    return Err(UnsupportedLayout);
                }
                seen[slot] = true;
                if id == TRACKS {
                    tracks = Some(e);
                }
            }
        }
    }
    if !seen[0] || budget.clusters == 0 {
        return Err(UnsupportedLayout);
    }
    tracks.ok_or(UnsupportedLayout)
}
