//! Laboratory only: exact `SegmentUID` and `DateUTC` of *this generated master*.
//! Use the pinned `MKVToolNix` parser to locate the leaves; never search for byte
//! patterns, guess a time zone, or round the JSON timestamp. No general EBML
//! decoder or command-line/date parser here.
use super::*;

pub(super) const EPOCH: &str = "2001-01-01T00:00:00Z";
const FF_EPOCH: &str = "2001-01-01T00:00:00.000000Z";

pub(super) struct FixtureHeader {
    source: SourceIdentity,
    // Date is a singleton: this trial can encode only EXACTLY the Matroska epoch.
    uid: u128,
    locations: Locations,
}

fn canonical_uid(s: &str) -> Option<u128> {
    let value = u128::from_str_radix(s, 16).ok()?;
    (value != 0 && format!("{value:032x}") == s).then_some(value)
}

/// The exact fixture dialect. In particular no Segment Family, previous/next
/// UID/filename, external chapter link, missing field, or future property.
fn declarations(inv: &Inventory) -> Result<u128, Error> {
    let root = &inv.mkvmerge.0;
    if !inv.blockers.is_empty()
        || !root
            .get("chapters")
            .and_then(|v| v.as_array())
            .is_some_and(Vec::is_empty)
    {
        return Err(Error::Input);
    }
    let props = root
        .get("container")
        .and_then(|v| v.get("properties"))
        .and_then(|v| v.as_object())
        .ok_or(Error::Input)?;
    if props.len() != 9
        || !props.keys().all(|k| {
            matches!(
                k.as_str(),
                "container_type"
                    | "date_local"
                    | "date_utc"
                    | "duration"
                    | "is_providing_timestamps"
                    | "muxing_application"
                    | "segment_uid"
                    | "timestamp_scale"
                    | "writing_application"
            )
        })
    {
        return Err(Error::Input);
    }
    let tags = inv
        .ffprobe
        .0
        .get("format")
        .and_then(|v| v.get("tags"))
        .and_then(|v| v.as_object())
        .ok_or(Error::Input)?;
    if props.get("date_utc").and_then(|v| v.as_str()) != Some(EPOCH)
        || tags
            .keys()
            .filter(|k| k.eq_ignore_ascii_case("creation_time"))
            .count()
            != 1
        || tags.get("creation_time").and_then(|v| v.as_str()) != Some(FF_EPOCH)
    {
        return Err(Error::Input);
    }
    props
        .get("segment_uid")
        .and_then(|v| v.as_str())
        .and_then(canonical_uid)
        .ok_or(Error::Input)
}

struct Locations {
    date: u64,
    uid: u64,
}
/// An exact, bounded dialect of mkvinfo 104's English positioned tree. Require
/// one Segment and one Segment Info, only known direct children, and precisely
/// one location for each leaf. Reject extra nesting or ambiguous positioning.
fn locate(text: &str) -> Option<Locations> {
    let mut segments = 0;
    let mut infos = 0;
    let mut inside = false;
    let mut seen = BTreeSet::new();
    let mut date = None;
    let mut uid = None;
    for line in text.lines() {
        if line.starts_with("+ ") {
            inside = false;
            if line.starts_with("+ Segment:") {
                segments += 1;
            }
        }
        if line.starts_with("|+ ") {
            inside = line.starts_with("|+ Segment information at ");
            if inside {
                infos += 1;
            }
        } else if inside {
            let (field, tail) = line.strip_prefix("| + ")?.split_once(": ")?;
            if !seen.insert(field) {
                return None;
            }
            let (_, pos) = tail.rsplit_once(" at ")?;
            let offset = pos.parse::<u64>().ok().filter(|n| n.to_string() == pos)?;
            match field {
                "Date" => date = Some(offset),
                "Segment UID" => uid = Some(offset),
                "Timestamp scale"
                | "Multiplexing application"
                | "Writing application"
                | "Duration" => (),
                _ => return None,
            }
        }
    }
    if segments != 1 || infos != 1 || seen.len() != 6 || date == uid {
        return None;
    }
    Some(Locations {
        date: date?,
        uid: uid?,
    })
}

fn leaves(file: &File, loc: &Locations, uid: u128) -> Result<(), Error> {
    // mkvinfo supplies the structural element offsets. Match only the *entire*
    // canonical encoded leaves produced by this fixture: 8 ns-count bytes
    // (zero since 2001), and 16 bytes of UID. Never trust rendered seconds.
    let mut date = [0; 11];
    let mut raw = [0; 19];
    file.read_exact_at(&mut date, loc.date)
        .map_err(|_| Error::Input)?;
    file.read_exact_at(&mut raw, loc.uid)
        .map_err(|_| Error::Input)?;
    if date != [0x44, 0x61, 0x88, 0, 0, 0, 0, 0, 0, 0, 0]
        || raw[..3] != [0x73, 0xa4, 0x90]
        || raw[3..] != uid.to_be_bytes()
    {
        return Err(Error::Input);
    }
    Ok(())
}

impl FixtureHeader {
    pub(super) async fn inspect(file: &File, inv: &Inventory) -> Result<Self, Error> {
        let check = || {
            let m = file.metadata().map_err(|_| Error::SourceChanged)?;
            (m.is_file()
                && m.nlink() <= 1
                && (1..=CAP).contains(&m.len())
                && identity(&m) == inv.source)
                .then_some(())
                .ok_or(Error::SourceChanged)
        };
        check()?;
        let uid = declarations(inv)?;
        let mut c = limited(Tool::Muxer.path()?.with_file_name("mkvinfo"))?;
        c.args([
            "--ui-language",
            "en_US",
            "--positions",
            "--all",
            "/proc/self/fd/0",
        ])
        .stdin(file.try_clone().map_err(|_| Error::Input)?);
        let (bytes, _) = probe::capture(c, Some(0)).await?;
        check()?;
        if bytes.len() > 128 << 10 {
            return Err(Error::ProbeLimit);
        }
        let loc = locate(std::str::from_utf8(&bytes).map_err(|_| Error::MediaMetadata)?)
            .ok_or(Error::MediaMetadata)?;
        leaves(file, &loc, uid)?;
        check()?;
        Ok(Self {
            source: inv.source.clone(),
            uid,
            locations: loc,
        })
    }

    /// Deliver only typed, canonical values through an anonymous read-only
    /// option file. In particular `MKVToolNix`'s `=filename` and multi-UID forms
    /// can never occur. No caller-supplied argv and no UID printed in argv.
    pub(super) fn options(&self, src: &PinnedFixture<'_>) -> Result<File, Error> {
        src.check()?;
        if src.source != self.source {
            return Err(Error::SourceChanged);
        }
        let data = serde_json::to_vec(&[
            "--segment-uid",
            &format!("{:032x}", self.uid),
            "--date",
            EPOCH,
        ])
        .map_err(|_| Error::Internal)?;
        let mut opts = anon()?;
        opts.write_all(&data).map_err(|_| Error::Internal)?;
        File::open(fd_path(&opts)).map_err(|_| Error::Internal)
    }
    /// Negative controls run solely on generated data. In particular change a
    /// nanosecond on an independent anonymous copy, never on the pinned input.
    pub(super) async fn check_rejections(
        &self,
        src: &PinnedFixture<'_>,
        inv: &Inventory,
    ) -> Result<(), Error> {
        for bad in [
            "=fixture.mkv",
            "0",
            "00000000000000000000000000000000",
            "0000000000000000000000000000000F",
            "00000000000000000000000000000001,2",
        ] {
            assert!(canonical_uid(bad).is_none());
        }
        let mut bad = inv.clone();
        bad.mkvmerge.0["container"]["properties"]["previous_segment_uid"] = serde_json::json!("00");
        assert!(declarations(&bad).is_err());
        let mut bad = inv.clone();
        bad.ffprobe.0["format"]["tags"]["CREATION_TIME"] = serde_json::json!(FF_EPOCH);
        assert!(declarations(&bad).is_err());
        let copy = IndependentCopy::from_fixture(src)?;
        copy.0
            .write_all_at(&[1], self.locations.date + 10)
            .map_err(|_| Error::Internal)?;
        let ro = File::open(fd_path(&copy.0)).map_err(|_| Error::Internal)?;
        drop(copy);
        let id = identity(&ro.metadata().map_err(|_| Error::Internal)?);
        let check = || {
            src.check()?;
            let m = ro.metadata().map_err(|_| Error::SourceChanged)?;
            (m.nlink() == 0 && identity(&m) == id)
                .then_some(())
                .ok_or(Error::SourceChanged)
        };
        let fresh = inspect_pinned(&ro, &id, check).await?;
        assert!(matches!(
            Self::inspect(&ro, inv).await,
            Err(Error::SourceChanged)
        ));
        assert!(Self::inspect(&ro, &fresh).await.is_err());
        assert!(leaves(&ro, &self.locations, self.uid).is_err());
        println!(
            "Rejected +1 ns on independent anonymous inode; both reported dates still match authored epoch: {}",
            declarations(&fresh).is_ok()
        );
        check()
    }

    pub(super) fn same_values(&self, other: &Self) -> bool {
        self.uid == other.uid
    }
}
