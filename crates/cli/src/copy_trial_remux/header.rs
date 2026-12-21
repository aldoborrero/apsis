//! Laboratory only: positioned header, timing and `TrackEntry` evidence for D2b.
//! Use the pinned `MKVToolNix` parser to locate the leaves; never search for byte
//! patterns, guess a time zone, or round the JSON timestamp. No general EBML
//! decoder or command-line/date parser here.
use super::*;
#[path = "track_bytes.rs"]
mod track_bytes;

pub(super) const EPOCH: &str = "2001-01-01T00:00:00Z";
const FF_EPOCH: &str = "2001-01-01T00:00:00.000000Z";

pub(super) struct FixtureHeader {
    source: SourceIdentity,
    // Date is a singleton: this trial can encode only EXACTLY the Matroska epoch.
    uid: u128,
    locations: Locations,
    pub(super) ticks: u16,
    entries: track_bytes::Entries,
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
    scale: u64,
    duration: u64,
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
    let mut scale = None;
    let mut duration = None;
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
                "Timestamp scale" => scale = Some(offset),
                "Duration" => duration = Some(offset),
                "Multiplexing application" | "Writing application" => (),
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
        scale: scale?,
        duration: duration?,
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

// Positioned leaves, not a second EBML reader. Accept only the two exact
// integral float values and the unit of the D2b fixture, not a tolerance.
fn segment_ticks(f: &File, loc: &Locations, inv: &Inventory) -> Result<u16, Error> {
    let mut scale = [0; 7];
    let mut duration = [0; 3];
    let mut payload = [0; 8];
    f.read_exact_at(&mut scale, loc.scale)
        .map_err(|_| Error::Input)?;
    f.read_exact_at(&mut duration, loc.duration)
        .map_err(|_| Error::Input)?;
    let width = match duration {
        [0x44, 0x89, 0x84] => 4,
        [0x44, 0x89, 0x88] => 8,
        _ => return Err(Error::Input),
    };
    f.read_exact_at(
        &mut payload[..width],
        loc.duration.checked_add(3).ok_or(Error::Input)?,
    )
    .map_err(|_| Error::Input)?;
    let props = &inv.mkvmerge.0["container"]["properties"];
    if scale != [0x2a, 0xd7, 0xb1, 0x83, 0x0f, 0x42, 0x40]
        || props["timestamp_scale"].as_u64() != Some(1_000_000)
    {
        return Err(Error::Input);
    }
    [256u16, 300]
        .into_iter()
        .find(|&n| {
            props["duration"].as_u64() == Some(u64::from(n) * 1_000_000)
                && if width == 4 {
                    payload[..4] == f32::from(n).to_be_bytes()
                } else {
                    payload == f64::from(n).to_be_bytes()
                }
        })
        .ok_or(Error::Input)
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
        let text = std::str::from_utf8(&bytes).map_err(|_| Error::MediaMetadata)?;
        let loc = locate(text).ok_or(Error::MediaMetadata)?;
        let entries = track_bytes::observe(text, file, inv).ok_or(Error::MediaMetadata)?;
        leaves(file, &loc, uid)?;
        let ticks = segment_ticks(file, &loc, inv)?;
        let padding = text
            .lines()
            .filter(|l| l.to_ascii_lowercase().contains("discard padding:"))
            .count();
        let delay = text
            .lines()
            .filter(|l| l.to_ascii_lowercase().contains("codec delay:"))
            .count();
        println!(
            "Positioned Segment Info: scale=1000000ns ticks={ticks}; mkvinfo reported DiscardPadding={padding} CodecDelay={delay} occurrences"
        );
        if padding != 0 || delay != 0 {
            return Err(Error::Input);
        }
        check()?;
        Ok(Self {
            source: inv.source.clone(),
            uid,
            locations: loc,
            ticks,
            entries,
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

    pub(super) fn check_stream_copy(&self, output: &Self) {
        assert!(track_bytes::check(&self.entries, &output.entries));
        assert!(track_bytes::wrong_dimension_rejected(
            &self.entries,
            &output.entries
        ));
        println!(
            "D2b TrackEntry payloads by UID: audio numbers 1↔3, video remains 2; DisplayWidth/Height each still 16 (1→4 octets). Remaining child bytes match, including CodecPrivate. A width/height value change is not a representation change."
        );
    }

    pub(super) fn same_values(&self, other: &Self) -> bool {
        self.uid == other.uid
    }
}
