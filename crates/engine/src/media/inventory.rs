//! Assemble two metadata observations; local numbers, ordering, and names are not identities.

use std::{collections::BTreeMap, fmt, num::NonZeroU64};

use serde::{
    Deserialize, Deserializer,
    de::{self, MapAccess, SeqAccess, Visitor},
};
use serde_json::{Map, Value};

use super::model::{
    Blocker, BlockerCode, Capture, Inventory, InventoryError, Mapping, Metadata, Stream, Track,
    TrackKind, TrackUid,
};

type Object = Map<String, Value>;

// Count all candidate pairs before doing any filtering. Truncating the graph
// would make an ambiguous association look unique.
fn check_budget(tracks: usize, streams: usize) -> Result<(), InventoryError> {
    match tracks.checked_mul(streams) {
        Some(0..=65_536) => Ok(()),
        _ => Err(InventoryError::CandidateLimit),
    }
}

// A normal Value parse silently takes the last duplicate key, even for an
// escaped spelling of `uid`, `properties` or `streams`. Do not choose one.
struct Document(Value);
impl<'de> Deserialize<'de> for Document {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Json;
        impl<'de> Visitor<'de> for Json {
            type Value = Document;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("unambiguous JSON metadata")
            }
            fn visit_unit<E>(self) -> Result<Document, E> {
                Ok(Document(Value::Null))
            }
            fn visit_bool<E>(self, v: bool) -> Result<Document, E> {
                Ok(Document(v.into()))
            }
            fn visit_u64<E>(self, v: u64) -> Result<Document, E> {
                Ok(Document(v.into()))
            }
            fn visit_i64<E>(self, v: i64) -> Result<Document, E> {
                Ok(Document(v.into()))
            }
            fn visit_f64<E>(self, v: f64) -> Result<Document, E> {
                Ok(Document(v.into()))
            }
            fn visit_str<E>(self, v: &str) -> Result<Document, E> {
                Ok(Document(v.into()))
            }
            fn visit_string<E>(self, v: String) -> Result<Document, E> {
                Ok(Document(v.into()))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Document, A::Error> {
                let mut values = Vec::new();
                while let Some(Document(v)) = a.next_element()? {
                    values.push(v);
                }
                Ok(Document(Value::Array(values)))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Document, A::Error> {
                let mut values = Object::new();
                while let Some(k) = a.next_key::<String>()? {
                    if values.contains_key(&k) {
                        return Err(de::Error::custom("duplicate member"));
                    }
                    values.insert(k, a.next_value::<Document>()?.0);
                }
                Ok(Document(Value::Object(values)))
            }
        }
        d.deserialize_any(Json)
    }
}

// Reject payload sections, not their words in titles or free-form tag names.
// This gate is for the documented modes of trusted probes, not a sanitizer
// for arbitrary user-provided JSON or for private text in metadata.
fn contains_payload(v: &Value) -> bool {
    match v {
        Value::Array(a) => a.iter().any(contains_payload),
        Value::Object(o) => o.iter().any(|(k, v)| {
            if let Some(tags) = v.as_object().filter(|_| k == "tags") {
                return tags.iter().any(|(name, value)| {
                    (!value.is_string() && payload_key(name)) || contains_payload(value)
                });
            }
            payload_key(k) || contains_payload(v)
        }),
        _ => false,
    }
}

fn payload_key(key: &str) -> bool {
    matches!(
        key,
        "packets"
            | "frames"
            | "packets_and_frames"
            | "show_data"
            | "extradata"
            | "data"
            | "payload"
            | "packet_payloads"
            | "frame_payloads"
            | "subtitle_payload"
            | "attachment_payload"
            | "waveform"
            | "dialogue"
            | "attachment_bytes"
            | "attachment_data"
            | "subtitle_text"
            | "transcript"
            | "transcripts"
            | "transcription"
            | "transcriptions"
            | "embedding"
            | "embeddings"
            | "samples"
            | "prediction"
            | "predictions"
            | "subtitles"
            | "audio_samples"
            | "packet_data"
            | "frame_data"
            | "extracted_attachments"
            | "extracted_subtitles"
    )
}

fn split(
    json: &str,
    field: &str,
    err: InventoryError,
) -> Result<(Metadata, Vec<Object>), InventoryError> {
    let Document(v) = serde_json::from_str(json).map_err(|_| err)?;
    if contains_payload(&v) {
        return Err(InventoryError::ForbiddenPayload);
    }
    let Value::Object(mut root) = v else {
        return Err(err);
    };
    let Some(Value::Array(rows)) = root.remove(field) else {
        return Err(err);
    };
    let rows = rows
        .into_iter()
        .map(|r| match r {
            Value::Object(o) => Ok(o),
            _ => Err(err),
        })
        .collect::<Result<_, _>>()?;
    Ok((Metadata(root), rows))
}

fn index(v: Option<&Value>) -> Option<u32> {
    v?.as_u64()?.try_into().ok()
}
pub(crate) fn uid(v: Option<&Value>) -> Option<TrackUid> {
    let v = v?;
    if v.is_string() {
        return TrackUid::deserialize(v).ok();
    }
    NonZeroU64::new(v.as_u64()?).map(TrackUid)
}
pub(super) fn kind(v: Option<&Value>, mkv: bool) -> TrackKind {
    match v.and_then(Value::as_str) {
        Some("video") => TrackKind::Video,
        Some("audio") => TrackKind::Audio,
        Some("subtitles") if mkv => TrackKind::Subtitle,
        Some("subtitle") if !mkv => TrackKind::Subtitle,
        Some("attachment") => TrackKind::Attachment,
        Some("data") => TrackKind::Data,
        _ => TrackKind::Other,
    }
}

// A Matroska PCM ID alone does not specify a sample width. Only compare
// these observed representations when both probes corroborate the width.
const PCM: &[(&str, u64, &str)] = &[
    ("A_PCM/INT/LIT", 16, "pcm_s16le"),
    ("A_PCM/INT/LIT", 24, "pcm_s24le"),
    ("A_PCM/FLOAT/IEEE", 32, "pcm_f32le"),
];

/// Single catalog for inventory corroboration and declarative skip codecs.
pub(crate) const VIDEO_CODEC_IDS: &[(&str, &str)] = &[
    ("V_FFV1", "ffv1"),
    ("V_MPEGH/ISO/HEVC", "hevc"),
    ("V_MPEG4/ISO/AVC", "h264"),
    ("V_MPEG4/ISO/ASP", "mpeg4"),
    ("V_AV1", "av1"),
    ("V_VP9", "vp9"),
    ("V_VP8", "vp8"),
    ("V_MPEG2", "mpeg2video"),
    ("V_MPEG1", "mpeg1video"),
    ("V_THEORA", "theora"),
];

// An explicit codec-ID crosswalk, not substring matching of display names.
fn codec(p: &Object) -> Result<&'static str, &'static str> {
    let id = p
        .get("codec_id")
        .and_then(Value::as_str)
        .ok_or("properties.codec_id")?;
    if PCM.iter().any(|&(mk, _, _)| mk == id) {
        let bits = p.get("audio_bits_per_sample").and_then(Value::as_u64);
        return PCM
            .iter()
            .find(|&&(mk, width, _)| mk == id && Some(width) == bits)
            .map(|&(_, _, name)| name)
            .ok_or("properties.audio_bits_per_sample");
    }
    if let Some(&(_, name)) = VIDEO_CODEC_IDS.iter().find(|&&(mk, _)| mk == id) {
        return Ok(name);
    }
    Ok(match id {
        "A_AAC" => "aac",
        "A_AC3" => "ac3",
        "A_EAC3" => "eac3",
        "A_DTS" => "dts",
        "A_FLAC" => "flac",
        "A_ALAC" => "alac",
        "A_WAVPACK4" => "wavpack",
        "A_TRUEHD" => "truehd",
        "A_OPUS" => "opus",
        "A_VORBIS" => "vorbis",
        "A_MPEG/L3" => "mp3",
        "A_MPEG/L2" => "mp2",
        "S_TEXT/UTF8" => "subrip",
        "S_TEXT/ASS" => "ass",
        "S_TEXT/SSA" => "ssa",
        "S_TEXT/WEBVTT" => "webvtt",
        "S_HDMV/PGS" => "hdmv_pgs_subtitle",
        "S_VOBSUB" => "dvd_subtitle",
        "S_DVBSUB" => "dvb_subtitle",
        _ => return Err("properties.codec_id"),
    })
}

fn probe_codec(f: &Object) -> Result<&str, &'static str> {
    let name = f
        .get("codec_name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && *s != "unknown")
        .ok_or("codec_name")?;
    if let Some(&(_, bits, _)) = PCM.iter().find(|&&(_, _, ff)| ff == name)
        && f.get("bits_per_sample").and_then(Value::as_u64) != Some(bits)
    {
        return Err("bits_per_sample");
    }
    Ok(name)
}

const FLAGS: &[(&str, &str)] = &[
    ("default_track", "default"),
    ("forced_track", "forced"),
    ("flag_hearing_impaired", "hearing_impaired"),
    ("flag_visual_impaired", "visual_impaired"),
    ("flag_text_descriptions", "descriptions"),
    ("flag_commentary", "comment"),
    ("flag_original", "original"),
];
pub(super) fn disposition(v: &Value) -> Option<bool> {
    match v.as_u64()? {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}
fn block(
    blockers: &mut Vec<Blocker>,
    code: BlockerCode,
    uid: Option<TrackUid>,
    field: impl Into<String>,
) {
    blockers.push(Blocker {
        code,
        uid,
        field: field.into(),
    });
}
fn counts<T: Ord>(xs: impl Iterator<Item = T>) -> BTreeMap<T, usize> {
    let mut m = BTreeMap::new();
    for x in xs {
        *m.entry(x).or_default() += 1;
    }
    m
}

fn check_format(m: &Object, f: &Object, blockers: &mut Vec<Blocker>) -> Result<(), InventoryError> {
    let container = m.get("container");
    let format = f.get("format");
    for (name, value, mkv) in [
        (
            "mkvmerge.container.type",
            container.and_then(|x| x.get("type")),
            true,
        ),
        (
            "ffprobe.format.format_name",
            format.and_then(|x| x.get("format_name")),
            false,
        ),
    ] {
        match value.and_then(Value::as_str) {
            Some("Matroska") if mkv => {}
            Some("matroska" | "matroska,webm") if !mkv => {}
            Some(_) => return Err(InventoryError::OutOfScope),
            None => block(blockers, BlockerCode::MissingEvidence, None, name),
        }
    }
    for field in ["recognized", "supported"] {
        if container
            .and_then(|x| x.get(field))
            .and_then(Value::as_bool)
            != Some(true)
        {
            block(
                blockers,
                BlockerCode::MissingEvidence,
                None,
                format!("mkvmerge.container.{field}"),
            );
        }
    }
    Ok(())
}

fn check_roots(
    m: &Object,
    f: &Object,
    n: usize,
    size: u64,
    blockers: &mut Vec<Blocker>,
) -> Result<(), InventoryError> {
    check_format(m, f, blockers)?;
    let format = f.get("format");
    for (source, obj, fields) in [
        (
            "mkvmerge",
            m,
            &["attachments", "chapters", "global_tags", "track_tags"][..],
        ),
        ("ffprobe", f, &["chapters"][..]),
    ] {
        for field in fields {
            if !obj
                .get(*field)
                .and_then(Value::as_array)
                .is_some_and(|a| a.iter().all(Value::is_object))
            {
                block(
                    blockers,
                    BlockerCode::MissingEvidence,
                    None,
                    format!("{source}.{field}"),
                );
            }
        }
    }
    for field in ["errors", "warnings"] {
        if !m
            .get(field)
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty)
        {
            block(
                blockers,
                BlockerCode::MissingEvidence,
                None,
                format!("mkvmerge.{field}"),
            );
        }
    }
    for key in ["warnings", "errors", "logs"] {
        if f.get(key)
            .is_some_and(|v| !v.as_array().is_some_and(Vec::is_empty))
        {
            block(
                blockers,
                BlockerCode::MissingEvidence,
                None,
                format!("ffprobe.{key}"),
            );
        }
    }
    if f.contains_key("error") {
        return Err(InventoryError::InvalidFfprobe);
    }
    if let Some(v) = format.and_then(|x| x.get("nb_streams"))
        && v.as_u64() != Some(n as u64)
    {
        block(
            blockers,
            BlockerCode::Conflict,
            None,
            "ffprobe.format.nb_streams",
        );
    }
    if let Some(v) = format.and_then(|x| x.get("size"))
        && v.as_str().and_then(|s| s.parse().ok()) != Some(size)
    {
        block(blockers, BlockerCode::Conflict, None, "ffprobe.format.size");
    }
    Ok(())
}

fn normal(s: &Stream) -> bool {
    s.kind != TrackKind::Attachment && !(s.kind == TrackKind::Video && pic(s) == Some(true))
}
fn pic(s: &Stream) -> Option<bool> {
    s.ffprobe
        .0
        .get("disposition")?
        .get("attached_pic")
        .and_then(disposition)
}

fn dimensions(v: &Value) -> Option<(u32, u32)> {
    let (w, h) = v.as_str()?.split_once('x')?;
    Some((
        w.parse::<u32>().ok().filter(|n| *n > 0)?,
        h.parse::<u32>().ok().filter(|n| *n > 0)?,
    ))
}

fn check_track(t: &Track, i: usize, id: Option<TrackUid>, blockers: &mut Vec<Blocker>) -> bool {
    let prev = blockers.len();
    let mut bad = |field: &str| {
        block(
            blockers,
            BlockerCode::MissingEvidence,
            id,
            format!("mkvmerge.tracks[{i}].{field}"),
        );
    };
    if t.kind == TrackKind::Other {
        bad("type");
    }
    let Some(p) = t.mkvmerge.0.get("properties").and_then(Value::as_object) else {
        bad("properties");
        return false;
    };
    if let Err(field) = codec(p) {
        bad(field);
    } else if !p.get("codec_id").and_then(Value::as_str).is_some_and(|s| {
        matches!(
            (s.as_bytes().first(), t.kind),
            (Some(b'V'), TrackKind::Video)
                | (Some(b'A'), TrackKind::Audio)
                | (Some(b'S'), TrackKind::Subtitle)
        )
    }) {
        bad("properties.codec_id");
    }
    if p.get("pixel_dimensions")
        .is_some_and(|v| dimensions(v).is_none())
    {
        bad("properties.pixel_dimensions");
    }
    for k in ["track_name", "language", "language_ietf"] {
        if p.get(k).is_some_and(|v| !v.is_string()) {
            bad(&format!("properties.{k}"));
        }
    }
    if p.get("audio_channels")
        .is_some_and(|v| v.as_u64().is_none_or(|n| n == 0))
    {
        bad("properties.audio_channels");
    }
    for k in FLAGS.iter().map(|&(k, _)| k).chain(["enabled_track"]) {
        if p.get(k).is_some_and(|v| !v.is_boolean()) {
            bad(&format!("properties.{k}"));
        }
    }
    prev == blockers.len()
}
fn check_stream(s: &Stream, i: usize, blockers: &mut Vec<Blocker>) -> bool {
    let prev = blockers.len();
    let mut bad = |field: &str| {
        block(
            blockers,
            BlockerCode::MissingEvidence,
            None,
            format!("ffprobe.streams[{i}].{field}"),
        );
    };
    let f = &s.ffprobe.0;
    if s.kind == TrackKind::Other {
        bad("codec_type");
    }
    if normal(s)
        && let Err(field) = probe_codec(f)
    {
        bad(field);
    }
    for k in ["width", "height"] {
        if f.get(k)
            .is_some_and(|v| index(Some(v)).is_none_or(|n| n == 0))
        {
            bad(k);
        }
    }
    if f.get("channels")
        .is_some_and(|v| v.as_u64().is_none_or(|n| n == 0))
    {
        bad("channels");
    }
    if let Some(d) = f.get("disposition")
        && !d
            .as_object()
            .is_some_and(|d| d.values().all(|v| disposition(v).is_some()))
    {
        bad("disposition");
    }
    if (s.kind == TrackKind::Video && pic(s).is_none())
        || (s.kind != TrackKind::Video && pic(s) == Some(true))
    {
        bad("disposition.attached_pic");
    }
    if let Some(tags) = f.get("tags")
        && !tags
            .as_object()
            .is_some_and(|t| t.values().all(Value::is_string))
    {
        bad("tags");
    }
    if let Some(tags) = f.get("tags").and_then(Value::as_object)
        && tags.keys().any(|k| {
            ["title", "language"]
                .iter()
                .any(|canonical| k != canonical && k.eq_ignore_ascii_case(canonical))
        })
    {
        bad("tags"); // Cannot silently ignore or select a case alias.
    }
    if let Some(sd) = f.get("side_data_list")
        && !sd
            .as_array()
            .is_some_and(|a| a.iter().all(Value::is_object))
    {
        bad("side_data_list");
    }
    prev == blockers.len()
}

// FFmpeg normally publishes legacy ISO. Some captures have a BCP47 tag.
// Compare the declared bases (including common ISO aliases), and never drop a
// disagreement between two explicitly qualified tags. Do not infer a region.
fn language_compatible(a: &str, b: &str) -> Option<bool> {
    let (a, b) = (a.to_ascii_lowercase(), b.to_ascii_lowercase());
    let (a, ax) = a
        .split_once('-')
        .map_or((a.as_str(), None), |(a, x)| (a, Some(x)));
    let (b, bx) = b
        .split_once('-')
        .map_or((b.as_str(), None), |(b, x)| (b, Some(x)));
    if super::iso::canonical_base(a)? != super::iso::canonical_base(b)? {
        return Some(false);
    }
    match (ax, bx) {
        (None, _) | (_, None) => Some(true),
        (Some(a), Some(b)) if a == b => Some(true),
        (Some(a), Some(b)) if super::iso::region_subtag(a) && super::iso::region_subtag(b) => {
            Some(false)
        }
        // A more specific script, variant, or old spelling is not evidence
        // that two rows differ. Leave such an edge unresolved.
        _ => None,
    }
}

// Comparable container declarations only. No HDR classification, frame
// analysis or inference from a missing field. Unlisted pairs are unresolved.
type PublishedCodes = &'static [(u64, &'static str)];
const COLOUR: &[(&str, &str, PublishedCodes)] = &[
    ("color_range", "color_range", &[(1, "tv"), (2, "pc")]),
    (
        "color_primaries",
        "color_primaries",
        &[
            (1, "bt709"),
            (5, "bt470bg"),
            (6, "smpte170m"),
            (9, "bt2020"),
        ],
    ),
    (
        "color_matrix_coefficients",
        "color_space",
        &[
            (0, "gbr"),
            (1, "bt709"),
            (5, "bt470bg"),
            (6, "smpte170m"),
            (9, "bt2020nc"),
            (10, "bt2020c"),
        ],
    ),
    (
        "color_transfer_characteristics",
        "color_transfer",
        &[
            (1, "bt709"),
            (6, "smpte170m"),
            (13, "iec61966-2-1"),
            (16, "smpte2084"),
            (18, "arib-std-b67"),
        ],
    ),
];

enum Pair {
    Excluded,
    Conflict(&'static str),
    Possible,
    Proven,
}
fn compare(t: &Track, s: &Stream) -> Pair {
    if !normal(s) || (t.kind != s.kind && t.kind != TrackKind::Other && s.kind != TrackKind::Other)
    {
        return Pair::Excluded;
    }
    let p = t.mkvmerge.0.get("properties");
    let prop = |k| p.and_then(|v| v.get(k));
    let f = &s.ffprobe.0;
    let tags = f.get("tags");
    let tag = |k| tags.and_then(|v| v.get(k)).and_then(Value::as_str);
    let mk = p.and_then(Value::as_object).and_then(|p| codec(p).ok());
    let ff = probe_codec(f).ok();
    if mk.zip(ff).is_some_and(|(a, b)| a != b) {
        return Pair::Conflict("codec_id");
    }
    if prop("track_name")
        .and_then(Value::as_str)
        .zip(tag("title"))
        .is_some_and(|(a, b)| a != b)
    {
        return Pair::Conflict("track_name");
    }
    let mut resolved = true;
    for &(k, d, values) in COLOUR {
        if let Some((a, b)) = prop(k).zip(f.get(d)) {
            match (
                a.as_u64()
                    .and_then(|n| values.iter().find(|(i, _)| *i == n)),
                b.as_str(),
            ) {
                (Some((_, expected)), Some(observed)) if *expected == observed => {}
                (Some(_), Some(observed)) if values.iter().any(|(_, v)| *v == observed) => {
                    return Pair::Conflict(k);
                }
                _ => resolved = false,
            }
        }
    }
    let probe_language = tag("language");
    let is_zxx = |tag: &str| tag.eq_ignore_ascii_case("zxx");
    let probe_zxx = probe_language.is_some_and(is_zxx);
    for k in ["language", "language_ietf"] {
        let declared = prop(k).and_then(Value::as_str);
        let declared_zxx = declared.is_some_and(is_zxx);
        // On video, zxx explicitly declares no linguistic content. It is
        // neither an ordinary ISO language nor a wildcard. Require both
        // legacy observations; an optional IETF declaration must agree too.
        if t.kind == TrackKind::Video
            && s.kind == TrackKind::Video
            && (k == "language" || declared.is_some())
            && (declared_zxx || probe_zxx)
        {
            resolved &= declared_zxx && probe_zxx;
            continue;
        }
        if let Some((a, b)) = declared.zip(probe_language) {
            match language_compatible(a, b) {
                Some(false) => return Pair::Conflict(k),
                None => resolved = false,
                Some(true) => {}
            }
        }
    }
    if let Some((w, h)) = prop("pixel_dimensions").and_then(dimensions)
        && (index(f.get("width")).is_some_and(|n| w != n)
            || index(f.get("height")).is_some_and(|n| h != n))
    {
        return Pair::Conflict("pixel_dimensions");
    }
    if prop("audio_channels")
        .and_then(Value::as_u64)
        .zip(f.get("channels").and_then(Value::as_u64))
        .is_some_and(|(a, b)| a != b)
    {
        return Pair::Conflict("audio_channels");
    }
    for &(k, d) in FLAGS {
        if prop(k)
            .and_then(Value::as_bool)
            .zip(
                f.get("disposition")
                    .and_then(|v| v.get(d))
                    .and_then(disposition),
            )
            .is_some_and(|(a, b)| a != b)
        {
            return Pair::Conflict(k);
        }
    }
    if resolved && mk.is_some() && ff.is_some() && t.kind == s.kind && t.kind != TrackKind::Other {
        Pair::Proven
    } else {
        Pair::Possible
    }
}

/// Observe every row of both captures, including incomplete and auxiliary ones.
/// The caller supplies bounded, successful, metadata-only captures of the
/// same pinned source. Some tool versions label `WebM` as `Matroska` /
/// `matroska,webm` too: these strings are not proof of the EBML `DocType`. A
/// caller requiring that distinction must verify it on the pinned input.
/// This function opens nothing.
pub fn build_inventory(
    mkvmerge: Capture<'_>,
    ffprobe: Capture<'_>,
) -> Result<Inventory, InventoryError> {
    if mkvmerge.source != ffprobe.source {
        return Err(InventoryError::SourceMismatch);
    }
    let (m, mt) = split(mkvmerge.json, "tracks", InventoryError::InvalidMkvmerge)?;
    let (f, fs) = split(ffprobe.json, "streams", InventoryError::InvalidFfprobe)?;
    let mut blockers = Vec::new();
    check_roots(&m.0, &f.0, fs.len(), mkvmerge.source.size, &mut blockers)?;
    check_budget(mt.len(), fs.len())?;
    let tracks = mt
        .into_iter()
        .map(|o| Track {
            uid: uid(o.get("properties").and_then(|v| v.get("uid"))),
            mkvmerge_id: index(o.get("id")),
            kind: kind(o.get("type"), true),
            mapping: Mapping::Missing,
            mkvmerge: Metadata(o),
        })
        .collect();
    let streams = fs
        .into_iter()
        .map(|o| Stream {
            global_index: index(o.get("index")),
            kind: kind(o.get("codec_type"), false),
            ffprobe: Metadata(o),
        })
        .collect();
    let mut inv = Inventory {
        source: mkvmerge.source.clone(),
        tracks,
        streams,
        mkvmerge: m,
        ffprobe: f,
        blockers,
    };
    check_segment(&mut inv);
    check_auxiliary(&mut inv);
    if inv.tracks.is_empty() || inv.streams.is_empty() {
        block(
            &mut inv.blockers,
            BlockerCode::MissingEvidence,
            None,
            "tracks/streams",
        );
    }
    correlate(&mut inv);
    Ok(inv)
}

// A count disagreement is an observation barrier, not a reconstruction of
// chapter editions. Matching counts do not prove identical trees or targets.
fn check_segment(inv: &mut Inventory) {
    let m = &inv.mkvmerge.0;
    let f = &inv.ffprobe.0;
    if let Some((mk, ff)) = m
        .get("chapters")
        .and_then(Value::as_array)
        .zip(f.get("chapters").and_then(Value::as_array))
    {
        let count = mk.iter().try_fold(0_u64, |sum, row| {
            sum.checked_add(row.get("num_entries")?.as_u64()?)
        });
        match count {
            Some(n) if n != ff.len() as u64 => block(
                &mut inv.blockers,
                BlockerCode::Conflict,
                None,
                "mkvmerge.chapters",
            ),
            None => block(
                &mut inv.blockers,
                BlockerCode::MissingEvidence,
                None,
                "mkvmerge.chapters.num_entries",
            ),
            _ => {}
        }
    }
    let mk = m
        .get("container")
        .and_then(|v| v.pointer("/properties/title"));
    let ff = f.get("format").and_then(|v| v.pointer("/tags/title"));
    if mk.is_some_and(|v| !v.is_string()) || ff.is_some_and(|v| !v.is_string()) {
        block(
            &mut inv.blockers,
            BlockerCode::MissingEvidence,
            None,
            "container.title",
        );
    } else if mk.zip(ff).is_some_and(|(a, b)| a != b) {
        block(
            &mut inv.blockers,
            BlockerCode::Conflict,
            None,
            "mkvmerge.container.properties.title",
        );
    }
}

// Compare coverage and *declared* attachment names/MIME as a multiset when
// both probes provide them; this is not an attachment-to-stream mapping.
fn check_auxiliary(inv: &mut Inventory) {
    let Some(attachments) = inv.mkvmerge.0.get("attachments").and_then(Value::as_array) else {
        return;
    };
    let auxiliary: Vec<_> = inv.streams.iter().filter(|s| !normal(s)).collect();
    if auxiliary.len() != attachments.len() {
        block(
            &mut inv.blockers,
            BlockerCode::Conflict,
            None,
            "mkvmerge.attachments",
        );
        return;
    }
    let mk: Option<Vec<_>> = attachments
        .iter()
        .map(|a| {
            Some((
                a.get("file_name")?.as_str()?,
                a.get("content_type")?.as_str()?,
            ))
        })
        .collect();
    let ff: Option<Vec<_>> = auxiliary
        .iter()
        .map(|s| {
            let t = s.ffprobe.0.get("tags")?;
            Some((t.get("filename")?.as_str()?, t.get("mimetype")?.as_str()?))
        })
        .collect();
    if let Some((mut mk, mut ff)) = mk.zip(ff) {
        mk.sort_unstable();
        ff.sort_unstable();
        if mk != ff {
            block(
                &mut inv.blockers,
                BlockerCode::Conflict,
                None,
                "mkvmerge.attachments",
            );
        }
    }
}

fn valid_tracks(
    tracks: &[Track],
    uids: &BTreeMap<TrackUid, usize>,
    blockers: &mut Vec<Blocker>,
) -> Vec<bool> {
    let ids = counts(tracks.iter().filter_map(|t| t.mkvmerge_id));
    tracks
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let u = t.uid.filter(|u| uids[u] == 1);
            let id_ok = t.mkvmerge_id.is_some_and(|k| ids[&k] == 1);
            if u.is_none() {
                block(
                    blockers,
                    BlockerCode::InvalidIdentity,
                    None,
                    format!("mkvmerge.tracks[{i}].properties.uid"),
                );
            }
            if !id_ok {
                block(
                    blockers,
                    BlockerCode::InvalidIdentity,
                    u,
                    format!("mkvmerge.tracks[{i}].id"),
                );
            }
            check_track(t, i, u, blockers) && u.is_some() && id_ok
        })
        .collect()
}

fn valid_streams(
    streams: &[Stream],
    indices: &BTreeMap<u32, usize>,
    blockers: &mut Vec<Blocker>,
) -> Vec<bool> {
    streams
        .iter()
        .enumerate()
        .map(|(i, s)| {
            if s.global_index.is_none_or(|k| indices[&k] != 1) {
                block(
                    blockers,
                    BlockerCode::InvalidIdentity,
                    None,
                    format!("ffprobe.streams[{i}].index"),
                );
            }
            check_stream(s, i, blockers)
        })
        .collect()
}

pub(super) fn index_groups(streams: &[Stream]) -> Option<BTreeMap<&str, Vec<u32>>> {
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    for s in streams {
        let ty = s
            .ffprobe
            .0
            .get("codec_type")?
            .as_str()
            .filter(|v| !v.is_empty())?;
        groups.entry(ty).or_default().push(s.global_index?);
    }
    for indices in groups.values_mut() {
        indices.sort_unstable();
    }
    Some(groups)
}

struct Candidates {
    edges: Vec<(usize, bool)>,
    conflict: Option<&'static str>,
}

fn candidates(t: &Track, streams: &[Stream], claims: &mut [usize]) -> Candidates {
    let mut result = Candidates {
        edges: Vec::new(),
        conflict: None,
    };
    for (j, s) in streams.iter().enumerate() {
        match compare(t, s) {
            Pair::Excluded => {}
            Pair::Conflict(field) => {
                result.conflict = Some(result.conflict.map_or(field, |f| f.min(field)));
            }
            pair => {
                result.edges.push((j, matches!(pair, Pair::Proven)));
                claims[j] += 1;
            }
        }
    }
    result
}

fn correlate(inv: &mut Inventory) {
    let Inventory {
        tracks,
        streams,
        blockers,
        ..
    } = inv;
    let uids = counts(tracks.iter().filter_map(|t| t.uid));
    let indices = counts(streams.iter().filter_map(|s| s.global_index));
    let track_ok = valid_tracks(tracks, &uids, blockers);
    let stream_ok = valid_streams(streams, &indices, blockers);
    let groups = (indices.len() == streams.len())
        .then(|| index_groups(streams))
        .flatten();
    let mut claims = vec![0usize; streams.len()];
    let graph: Vec<_> = tracks
        .iter()
        .map(|t| candidates(t, streams, &mut claims))
        .collect();
    let mut covered = vec![false; streams.len()];
    for (
        i,
        (
            t,
            Candidates {
                edges: candidates,
                conflict,
            },
        ),
    ) in tracks.iter_mut().zip(graph).enumerate()
    {
        let u = t.uid.filter(|u| uids[u] == 1);
        t.mapping = match candidates.as_slice() {
            [] if conflict.is_some() => {
                block(
                    blockers,
                    BlockerCode::Conflict,
                    u,
                    format!("mkvmerge.tracks[{i}].properties.{}", conflict.unwrap()),
                );
                Mapping::Conflict
            }
            [] => Mapping::Missing,
            &[(j, true)] if track_ok[i] && stream_ok[j] && claims[j] == 1 && groups.is_some() => {
                let global_index = streams[j].global_index.unwrap();
                let ty = streams[j].ffprobe.0["codec_type"].as_str().unwrap();
                // A zero-based rank of unique u32 global indices fits u32.
                let rank = groups.as_ref().unwrap()[ty]
                    .binary_search(&global_index)
                    .unwrap();
                covered[j] = true;
                Mapping::Unique {
                    global_index,
                    type_index: u32::try_from(rank).unwrap(),
                }
            }
            &[(j, _)] if claims[j] == 1 => Mapping::Missing,
            _ => {
                let mut indices: Vec<_> = candidates
                    .iter()
                    .filter_map(|&(j, _)| streams[j].global_index)
                    .collect();
                indices.sort_unstable();
                indices.dedup();
                Mapping::Ambiguous {
                    global_indices: indices,
                }
            }
        };
        if !matches!(t.mapping, Mapping::Unique { .. } | Mapping::Conflict) {
            block(
                blockers,
                BlockerCode::UnprovenMapping,
                u,
                format!("mkvmerge.tracks[{i}].mapping"),
            );
        }
    }
    for (j, s) in streams.iter().enumerate() {
        if normal(s) && !covered[j] {
            block(
                blockers,
                BlockerCode::UnprovenMapping,
                None,
                format!("ffprobe.streams[{j}]"),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::model::SourceIdentity;
    use serde_json::json;

    const SOURCE: SourceIdentity = SourceIdentity {
        device: 1,
        inode: 2,
        size: 42,
        mtime_ns: 3,
        ctime_ns: 4,
    };
    #[test]
    fn matching_budget_is_inclusive_and_never_wraps() {
        assert_eq!(check_budget(255, 257), Ok(()));
        assert_eq!(check_budget(256, 256), Ok(()));
        assert_eq!(check_budget(257, 256), Err(InventoryError::CandidateLimit));
        assert_eq!(
            check_budget(usize::MAX, 2),
            Err(InventoryError::CandidateLimit)
        );
    }

    fn capture(json: &str) -> Capture<'_> {
        Capture {
            source: &SOURCE,
            json,
        }
    }
    fn roots(tracks: Value, streams: Value) -> (Value, Value) {
        let mut mkv = json!({"container":{"type":"Matroska","supported":true,"recognized":true}, "errors":[], "warnings":[],"attachments":[],"chapters":[],"global_tags":[],"track_tags":[]});
        let mut ff = json!({"format":{"format_name":"matroska,webm"}, "chapters":[]});
        mkv["tracks"] = tracks;
        ff["streams"] = streams;
        (mkv, ff)
    }
    fn audio(id: u32, u: u64) -> Value {
        json!({"id":id,"type":"audio","properties":{"number":91,"uid":u,"codec_id":"A_OPUS","audio_channels":2,"language":"spa","language_ietf":"es-MX","track_name":"Original","forced_track":false}})
    }
    fn opus(i: u32) -> Value {
        json!({"index":i,"codec_type":"audio","codec_name":"opus","channels":2,"tags":{"title":"Original","language":"spa"},"disposition":{"forced":0}})
    }
    fn pair() -> (Value, Value) {
        roots(json!([audio(8, u64::MAX)]), json!([opus(11)]))
    }
    fn observe(m: &Value, f: &Value) -> Inventory {
        build_inventory(capture(&m.to_string()), capture(&f.to_string())).unwrap()
    }
    fn unique(i: u32, t: u32) -> Mapping {
        Mapping::Unique {
            global_index: i,
            type_index: t,
        }
    }
    fn has(inv: &Inventory, code: BlockerCode, field: &str) -> bool {
        inv.blockers
            .iter()
            .any(|b| b.code == code && b.field == field)
    }

    #[test]
    fn observed_codec_ids_bind_without_using_row_or_selector_order() {
        let cases = [
            ("V_MPEG4/ISO/ASP", "mpeg4", None),
            ("A_ALAC", "alac", None),
            ("A_WAVPACK4", "wavpack", None),
            ("A_PCM/INT/LIT", "pcm_s16le", Some(16)),
            ("A_PCM/INT/LIT", "pcm_s24le", Some(24)),
            ("A_PCM/FLOAT/IEEE", "pcm_f32le", Some(32)),
        ];
        let mut tracks = Vec::new();
        let mut streams = Vec::new();
        for (i, (id, name, bits)) in cases.into_iter().enumerate() {
            let kind = if i == 0 { "video" } else { "audio" };
            let mut t = json!({"id":i,"type":kind,"properties":{"uid":100+i,"codec_id":id}});
            let mut s = json!({"index":10-i,"codec_type":kind,"codec_name":name,"disposition":{"attached_pic":0}});
            if let Some(bits) = bits {
                t["properties"]["audio_bits_per_sample"] = json!(bits);
                s["bits_per_sample"] = json!(bits);
            }
            tracks.push(t);
            streams.push(s);
        }
        streams.reverse();
        let (m, f) = roots(json!(tracks), json!(streams));
        let inv = observe(&m, &f);
        assert_eq!(inv.blockers, []);
        for (i, t) in inv.tracks.iter().enumerate() {
            let i = u32::try_from(i).unwrap();
            assert_eq!(t.mapping, unique(10 - i, if i == 0 { 0 } else { 5 - i }));
        }
    }

    #[test]
    fn incomplete_pcm_cannot_release_another_tracks_contested_stream() {
        let (mut m, mut f) = roots(
            json!([audio(0, 41), audio(1, 42)]),
            json!([opus(1), opus(0)]),
        );
        for t in m["tracks"].as_array_mut().unwrap() {
            t["properties"]["codec_id"] = json!("A_PCM/INT/LIT");
            t["properties"]["audio_bits_per_sample"] = json!(16);
        }
        for s in f["streams"].as_array_mut().unwrap() {
            s["codec_name"] = json!("pcm_s16le");
            s["bits_per_sample"] = json!(16);
        }
        // Two correctly identified codecs still do not identify two tracks.
        let ambiguous = Mapping::Ambiguous {
            global_indices: vec![0, 1],
        };
        let inv = observe(&m, &f);
        assert!(inv.tracks.iter().all(|t| t.mapping == ambiguous));
        // One width is unknown. A distinct known width on the opposite side
        // must not turn the other track's sole candidate into an exclusive claim.
        f["streams"][0]["codec_name"] = json!("pcm_s24le");
        f["streams"][0]["bits_per_sample"] = json!(24);
        m["tracks"][1]["properties"]
            .as_object_mut()
            .unwrap()
            .remove("audio_bits_per_sample");
        let inv = observe(&m, &f);
        assert_eq!(
            inv.tracks[0].mapping,
            Mapping::Ambiguous {
                global_indices: vec![0]
            }
        );
        assert_eq!(inv.tracks[1].mapping, ambiguous);
        assert!(has(
            &inv,
            BlockerCode::MissingEvidence,
            "mkvmerge.tracks[1].properties.audio_bits_per_sample"
        ));

        // A probe that disagrees with its own PCM codec name is not proof.
        m["tracks"][1]["properties"]["audio_bits_per_sample"] = json!(24);
        f["streams"][0]["bits_per_sample"] = json!(16);
        let inv = observe(&m, &f);
        assert_eq!(inv.tracks[0].mapping, ambiguous);
        assert_eq!(
            inv.tracks[1].mapping,
            Mapping::Ambiguous {
                global_indices: vec![1]
            }
        );
        assert!(has(
            &inv,
            BlockerCode::MissingEvidence,
            "ffprobe.streams[0].bits_per_sample"
        ));
    }

    #[test]
    fn flac_container_rate_and_decoder_rate_do_not_identify_a_track() {
        let (mut m, mut f) = roots(
            json!([audio(0, 41), audio(1, 42)]),
            json!([opus(6), opus(7)]),
        );
        // Changing just the two Matroska SamplingFrequency values in a copy
        // of a fixture swaps mkvmerge's declarations, not the FLAC streams.
        for (i, (declared, decoded)) in [(48000, "44100"), (44100, "48000")].into_iter().enumerate()
        {
            let p = &mut m["tracks"][i]["properties"];
            p["codec_id"] = json!("A_FLAC");
            p["audio_sampling_frequency"] = json!(declared);
            f["streams"][i]["codec_name"] = json!("flac");
            f["streams"][i]["sample_rate"] = json!(decoded);
        }
        let inv = observe(&m, &f);
        assert!(inv.tracks.iter().all(|t| t.mapping
            == Mapping::Ambiguous {
                global_indices: vec![6, 7]
            }));
        assert_ne!(inv.blockers, []);
    }

    #[test]
    fn declared_aliases_are_shared_without_inventing_regions_or_binding_unknowns() {
        use crate::media::{languages::analyze_languages, model::EvidenceState};
        for (iso, ietf, probe, base, region, unique_pair) in [
            (Some("cze"), Some("cs"), Some("ces"), Some("cs"), None, true),
            (Some("spa"), None, Some("es"), Some("es"), None, true),
            (
                Some("spa"),
                Some("es-MX"),
                Some("es-ES"),
                Some("es"),
                Some("MX"),
                false,
            ),
            (Some("zzz"), None, Some("qqq"), None, None, false),
            (None, None, None, None, None, true),
        ] {
            let (mut m, mut f) = pair();
            let properties = m["tracks"][0]["properties"].as_object_mut().unwrap();
            for (key, value) in [("language", iso), ("language_ietf", ietf)] {
                properties.remove(key);
                if let Some(value) = value {
                    properties.insert(key.into(), json!(value));
                }
            }
            let tags = f["streams"][0]["tags"].as_object_mut().unwrap();
            tags.remove("language");
            if let Some(value) = probe {
                tags.insert("language".into(), json!(value));
            }
            let inv = observe(&m, &f);
            let report = analyze_languages(&inv);
            let label = &report.by_uid[&inv.tracks[0].uid.unwrap()];
            assert_eq!(inv.blockers.is_empty(), unique_pair);
            assert_eq!(
                (label.language.as_deref(), label.region.as_deref()),
                (base, region)
            );
            assert_eq!(
                label.probe_language.as_deref(),
                probe.filter(|_| unique_pair)
            );
            if !unique_pair || base.is_none() || iso == Some("spa") {
                assert_ne!(label.state, EvidenceState::Consistent);
            }
        }
    }

    #[test]
    fn separated_raw_objects_and_all_number_spaces() {
        let (mut m, mut f) = pair();
        m["attachments"] = json!([{"id":1,"file_name":"poster.jpg","content_type":"image/jpeg","properties":{"uid":18_446_744_073_709_551_614_u64}}, {"id":2,"file_name":"a.ttf","content_type":"font/ttf","size":3}]);
        m["global_tags"] = json!([{"num_entries":2,"future_target":[9,9,7]}]);
        m["chapters"] = json!([{"num_entries":1}]);
        f["chapters"] = json!([{"id":3,"tags":{"title":"Chapter"}}]);
        m["track_tags"] = json!([{"track_id":8,"num_entries":1}]);
        m["container"]["properties"] = json!({"title":"Synthetic","next_segment_uid":"abc"});
        let tracks = m["tracks"].as_array_mut().unwrap();
        tracks.push(json!({"id":3,"type":"video","properties":{"uid":"9007199254740993","codec_id":"V_MPEGH/ISO/HEVC","pixel_dimensions":"320x200"}}));
        tracks.push(json!({"id":5,"type":"video","properties":{"uid":73,"codec_id":"V_MPEGH/ISO/HEVC","pixel_dimensions":"64x64"}}));
        let streams = f["streams"].as_array_mut().unwrap();
        streams.push(json!({"index":7,"codec_type":"video","codec_name":"hevc","width":64,"height":64,"disposition":{"attached_pic":0}}));
        streams.push(json!({"index":1,"codec_type":"video","codec_name":"mjpeg","disposition":{"attached_pic":1},"tags":{"filename":"poster.jpg","mimetype":"image/jpeg"}}));
        streams.push(json!({"index":2,"codec_type":"attachment","tags":{"filename":"a.ttf","mimetype":"font/ttf"}}));
        streams.push(json!({"index":3,"codec_type":"video","codec_name":"hevc","width":320,"height":200,"disposition":{"attached_pic":0},"color_transfer":"smpte2084","color_primaries":"bt2020","side_data_list":[{"side_data_type":"DOVI configuration record"},{"side_data_type":"Mastering display metadata","max_luminance":"1000/1"}],"future":null}));
        let inv = observe(&m, &f);
        assert_eq!(inv.blockers, vec![]);
        assert_eq!(
            inv.tracks
                .iter()
                .map(|t| t.mapping.clone())
                .collect::<Vec<_>>(),
            vec![unique(11, 0), unique(3, 1), unique(7, 2)]
        );
        assert_eq!(inv.tracks[0].uid.unwrap().0.get(), u64::MAX);
        assert_eq!(inv.tracks[1].uid.unwrap().0.get(), 9_007_199_254_740_993);
        assert_eq!(inv.tracks[0].mkvmerge_id, Some(8));
        assert!(
            !inv.tracks[0].mkvmerge.0["properties"]
                .as_object()
                .unwrap()
                .contains_key("enabled_track")
        );
        for (t, row) in inv.tracks.iter().zip(
            m.as_object_mut()
                .unwrap()
                .remove("tracks")
                .unwrap()
                .as_array()
                .unwrap(),
        ) {
            assert_eq!(&t.mkvmerge.0, row.as_object().unwrap());
        }
        for (s, row) in inv.streams.iter().zip(
            f.as_object_mut()
                .unwrap()
                .remove("streams")
                .unwrap()
                .as_array()
                .unwrap(),
        ) {
            assert_eq!(&s.ffprobe.0, row.as_object().unwrap());
        }
        assert_eq!(&inv.mkvmerge.0, m.as_object().unwrap());
        assert_eq!(&inv.ffprobe.0, f.as_object().unwrap());
    }
    #[test]
    fn neither_order_local_ids_nor_elimination_break_ties() {
        let (m, mut f) = roots(
            json!([audio(10, 41), audio(0, 42)]),
            json!([opus(0), opus(10)]),
        );
        for expected in [vec![0, 10], vec![0]] {
            let inv = observe(&m, &f);
            assert_ne!(inv.blockers, []);
            for t in inv.tracks {
                assert_eq!(
                    t.mapping,
                    Mapping::Ambiguous {
                        global_indices: expected.clone()
                    }
                );
            }
            f["streams"].as_array_mut().unwrap().pop();
        }
        let (mut m, mut f) = roots(
            json!([audio(0, 41), audio(1, 42)]),
            json!([opus(0), opus(1)]),
        );
        // t0 could match either stream; t1 has just s1 but cannot claim it.
        m["tracks"][0]["properties"]
            .as_object_mut()
            .unwrap()
            .remove("track_name");
        f["streams"][0]["tags"]["title"] = json!("Different");
        let inv = observe(&m, &f);
        assert_eq!(
            inv.tracks[1].mapping,
            Mapping::Ambiguous {
                global_indices: vec![1]
            }
        );
        assert_eq!(
            inv.tracks[0].mapping,
            Mapping::Ambiguous {
                global_indices: vec![0, 1]
            }
        );
    }
    #[test]
    fn subtitle_titles_only_separate_complete_noncontested_pairs() {
        for (codec_id, name) in [("S_TEXT/UTF8", "subrip"), ("S_TEXT/ASS", "ass")] {
            let track = |id, title| json!({"id":id,"type":"subtitles","properties":{"uid":100+id,"codec_id":codec_id,"language":"eng","track_name":title,"default_track":false}});
            let stream = |index, title| json!({"index":index,"codec_type":"subtitle","codec_name":name,"tags":{"language":"eng","title":title},"disposition":{"default":0}});
            let (m, f) = roots(
                json!([track(0, "Alpha"), track(1, "Beta")]),
                json!([stream(8, "Beta"), stream(9, "Alpha")]),
            );
            let inv = observe(&m, &f);
            assert_eq!(inv.blockers, []);
            assert_eq!(inv.tracks[0].mapping, unique(9, 1));
            assert_eq!(inv.tracks[1].mapping, unique(8, 0));

            // Repeated nonempty titles and identical flags are not identity.
            let (same_m, same_f) = roots(
                json!([track(0, "Alpha"), track(1, "Alpha")]),
                json!([stream(8, "Alpha"), stream(9, "Alpha")]),
            );
            let repeated = observe(&same_m, &same_f);
            let both = Mapping::Ambiguous {
                global_indices: vec![8, 9],
            };
            assert!(repeated.tracks.iter().all(|t| t.mapping == both));

            // A missing title on either side keeps a competing edge. Do not
            // prefer the exact title on the other edge, even if it is nonempty.
            for (mk_missing, ff_missing) in [(true, false), (false, true), (true, true)] {
                let (mut m, mut f) = (m.clone(), f.clone());
                if mk_missing {
                    m["tracks"][1]["properties"]
                        .as_object_mut()
                        .unwrap()
                        .remove("track_name");
                }
                if ff_missing {
                    f["streams"][0]["tags"]
                        .as_object_mut()
                        .unwrap()
                        .remove("title");
                }
                let inv = observe(&m, &f);
                assert!(
                    inv.tracks
                        .iter()
                        .all(|t| matches!(t.mapping, Mapping::Ambiguous { .. }))
                );
                assert!(
                    inv.blockers
                        .iter()
                        .any(|b| b.code == BlockerCode::UnprovenMapping)
                );
            }
        }
    }

    #[test]
    fn webvtt_title_and_flags_cannot_supply_a_missing_probe_codec() {
        let (m, mut f) = roots(
            json!([{"id":0,"type":"subtitles","properties":{"uid":2,"codec_id":"S_TEXT/WEBVTT","track_name":"Alpha","default_track":false}}]),
            json!([{"index":8,"codec_type":"subtitle","tags":{"title":"Alpha"},"disposition":{"default":0}}]),
        );
        let inv = observe(&m, &f);
        assert_eq!(inv.tracks[0].mapping, Mapping::Missing);
        assert!(has(
            &inv,
            BlockerCode::MissingEvidence,
            "ffprobe.streams[0].codec_name"
        ));
        f["streams"][0]["codec_name"] = json!("webvtt");
        let inv = observe(&m, &f);
        assert_eq!(inv.blockers, []);
        assert_eq!(inv.tracks[0].mapping, unique(8, 0));
    }

    #[test]
    fn unresolved_candidate_prevents_false_uniqueness() {
        let (mut m, f) = roots(json!([audio(0, 41), audio(1, 42)]), json!([opus(0)]));
        m["tracks"][1]["properties"]["codec_id"] = json!("A_FUTURE");
        let inv = observe(&m, &f);
        assert_eq!(
            inv.tracks[0].mapping,
            Mapping::Ambiguous {
                global_indices: vec![0]
            }
        );
        let (mut m, f) = pair();
        m["tracks"][0]["properties"]
            .as_object_mut()
            .unwrap()
            .remove("codec_id");
        assert_eq!(observe(&m, &f).tracks[0].mapping, Mapping::Missing);
    }
    #[test]
    fn invalid_uids_remain_rows_not_keys() {
        let (m, f) = pair();
        for raw in [
            "null",
            "false",
            "0",
            "-1",
            "18446744073709551616",
            "1.0",
            "1e0",
            "\"01\"",
            "\"+1\"",
            "\"0\"",
            "\"18446744073709551616\"",
        ] {
            let text = m.to_string().replace("18446744073709551615", raw);
            let inv = build_inventory(capture(&text), capture(&f.to_string())).unwrap();
            assert_eq!(inv.tracks[0].uid, None, "{raw}");
            assert!(has(
                &inv,
                BlockerCode::InvalidIdentity,
                "mkvmerge.tracks[0].properties.uid"
            ));
            assert_eq!(inv.tracks[0].mapping, Mapping::Missing);
        }
        let (mut m, f) = roots(
            json!([audio(8, 41), audio(9, 41), audio(10, 42)]),
            json!([opus(1)]),
        );
        m["tracks"][2]["properties"]
            .as_object_mut()
            .unwrap()
            .remove("uid");
        let inv = observe(&m, &f);
        assert_eq!(inv.tracks.len(), 3);
        assert_eq!(inv.tracks[0].uid, inv.tracks[1].uid);
        assert_eq!(inv.tracks[2].uid, None);
        assert!(inv.blockers.iter().all(|b| b.uid.is_none()));
    }
    #[test]
    fn malformed_local_numbers_do_not_supply_selectors() {
        let (m, mut f) = pair();
        f["streams"]
            .as_array_mut()
            .unwrap()
            .push(json!({"codec_type":"attachment","index":11}));
        for raw in [
            json!(11),
            Value::Null,
            json!("11"),
            json!(-1),
            json!(4_294_967_296_u64),
        ] {
            f["streams"][1]["index"] = raw;
            let inv = observe(&m, &f);
            assert_eq!(inv.tracks[0].mapping, Mapping::Missing);
            assert!(has(
                &inv,
                BlockerCode::InvalidIdentity,
                "ffprobe.streams[1].index"
            ));
        }
        let (m, f) = roots(json!([audio(8, 41), audio(8, 42)]), json!([opus(8)]));
        assert!(has(
            &observe(&m, &f),
            BlockerCode::InvalidIdentity,
            "mkvmerge.tracks[0].id"
        ));
    }
    #[test]
    fn incompatible_facts_and_invalid_values_remain_visible() {
        for (key, value) in [
            ("codec_id", json!("A_FLAC")),
            ("language", json!("eng")),
            ("language_ietf", json!("en-US")),
            ("track_name", json!("original")),
            ("audio_channels", json!(6)),
            ("forced_track", json!(true)),
        ] {
            let (mut m, f) = pair();
            m["tracks"][0]["properties"][key] = value;
            let inv = observe(&m, &f);
            assert_eq!(inv.tracks[0].mapping, Mapping::Conflict, "{key}");
            assert!(has(
                &inv,
                BlockerCode::Conflict,
                &format!("mkvmerge.tracks[0].properties.{key}")
            ));
        }
        let (mut m, mut f) = pair();
        m["tracks"][0]["properties"]["forced_track"] = Value::Null;
        let inv = observe(&m, &f);
        assert_eq!(inv.tracks[0].mapping, Mapping::Missing);
        assert!(inv.tracks[0].mkvmerge.0["properties"]["forced_track"].is_null());
        m["tracks"][0]["properties"]
            .as_object_mut()
            .unwrap()
            .remove("forced_track");
        assert_eq!(observe(&m, &f).blockers, []);
        f["streams"][0]["disposition"]["forced"] = json!(false);
        assert!(has(
            &observe(&m, &f),
            BlockerCode::MissingEvidence,
            "ffprobe.streams[0].disposition"
        ));
    }
    fn bt709_hevc() -> (Value, Value) {
        roots(
            json!([{"id":3,"type":"video","properties":{"uid":42,"codec_id":"V_MPEGH/ISO/HEVC","pixel_dimensions":"64x64","language":"zxx","color_matrix_coefficients":1,"color_primaries":1,"color_transfer_characteristics":1,"color_range":1}}]),
            json!([{"index":8,"codec_type":"video","codec_name":"hevc","width":64,"height":64,"disposition":{"attached_pic":0},"tags":{"language":"zxx"},"color_space":"bt709","color_primaries":"bt709","color_transfer":"bt709","color_range":"tv"}]),
        )
    }

    #[test]
    fn video_zxx_requires_explicit_agreement_without_waiving_other_checks() {
        let (m, f) = bt709_hevc();
        let agreed = observe(&m, &f);
        assert_eq!(agreed.tracks[0].mapping, unique(8, 0));
        assert_eq!(agreed.blockers, []);
        for (mk, ff) in [
            ("zxx", "und"),
            ("und", "zxx"),
            ("zxx", "eng"),
            ("eng", "zxx"),
            ("zxx", ""),
            ("", "zxx"),
        ] {
            let (mut m, mut f) = (m.clone(), f.clone());
            for (obj, lang) in [
                (&mut m["tracks"][0]["properties"], mk),
                (&mut f["streams"][0]["tags"], ff),
            ] {
                if lang.is_empty() {
                    obj.as_object_mut().unwrap().remove("language");
                } else {
                    obj["language"] = json!(lang);
                }
            }
            assert_eq!(
                observe(&m, &f).tracks[0].mapping,
                Mapping::Missing,
                "{mk}/{ff}"
            );
        }
        let mut m = m;
        m["tracks"][0]["properties"]["language_ietf"] = json!("en");
        assert_eq!(observe(&m, &f).tracks[0].mapping, Mapping::Missing);
        m["tracks"][0]["properties"]["language_ietf"] = json!("ZxX");
        let mut f = f;
        f["streams"][0]["color_transfer"] = json!("smpte2084");
        assert_eq!(observe(&m, &f).tracks[0].mapping, Mapping::Conflict);
    }

    #[test]
    fn video_zxx_ascii_case_preserves_the_original_declarations() {
        for (mk, ff, ietf) in [
            ("zxx", "zxx", Some("ZXX")),
            ("ZxX", "zxx", None),
            ("zxx", "zXX", None),
            ("zxX", "ZXX", Some("ZxX")),
        ] {
            let (mut m, mut f) = bt709_hevc();
            let props = &mut m["tracks"][0]["properties"];
            props["language"] = json!(mk);
            if let Some(tag) = ietf {
                props["language_ietf"] = json!(tag);
            }
            f["streams"][0]["tags"]["language"] = json!(ff);
            let inv = observe(&m, &f);
            assert_eq!(inv.tracks[0].mapping, unique(8, 0), "{mk}/{ff}/{ietf:?}");
            assert_eq!(inv.blockers, []);
            let stored = &inv.tracks[0].mkvmerge.0["properties"];
            assert_eq!(stored["language"], mk);
            assert_eq!(
                stored.get("language_ietf"),
                m["tracks"][0]["properties"].get("language_ietf")
            );
            assert_eq!(inv.streams[0].ffprobe.0["tags"]["language"], ff);
        }
    }

    #[test]
    fn video_zxx_ascii_case_cannot_bypass_corroboration() {
        for (mk, ff, ietf) in [
            (None, Some("ZXX"), None),
            (Some("ZxX"), None, None),
            (None, Some("zXX"), Some("ZXX")),
            (Some("ZxX"), None, Some("zxx")),
            (None, None, Some("ZXX")),
            (Some("ZXX"), Some("eng"), None),
            (Some("und"), Some("zXx"), None),
            (Some("ZxX"), Some("zXX"), Some("en")),
            (Some("ZxX"), Some("zXX"), Some("zXx-US")),
            (Some("ZxX-US"), Some("zXX"), Some("ZXX")),
            (Some("ZxX"), Some("zXX-US"), Some("ZXX")),
            (Some("ZxX-US"), Some("zXX-US"), None),
        ] {
            let (mut m, mut f) = bt709_hevc();
            for (obj, tag) in [
                (&mut m["tracks"][0]["properties"], mk),
                (&mut f["streams"][0]["tags"], ff),
            ] {
                if let Some(tag) = tag {
                    obj["language"] = json!(tag);
                } else {
                    obj.as_object_mut().unwrap().remove("language");
                }
            }
            if let Some(tag) = ietf {
                m["tracks"][0]["properties"]["language_ietf"] = json!(tag);
            }
            let inv = observe(&m, &f);
            assert_eq!(
                inv.tracks[0].mapping,
                Mapping::Missing,
                "{mk:?}/{ff:?}/{ietf:?}"
            );
            assert_ne!(inv.blockers, []);
        }
    }

    #[test]
    fn zxx_does_not_become_a_language_or_a_general_metadata_match() {
        assert_eq!(language_compatible("zxx", "zxx"), None);
        for (ty, ff_type, codec_id, codec_name) in [
            ("audio", "audio", "A_OPUS", "opus"),
            ("subtitles", "subtitle", "S_TEXT/UTF8", "subrip"),
        ] {
            let (m, f) = roots(
                json!([{"id":1,"type":ty,"properties":{"uid":42,"codec_id":codec_id,"language":"ZxX"}}]),
                json!([{"index":8,"codec_type":ff_type,"codec_name":codec_name,"tags":{"language":"zXX"}}]),
            );
            assert_eq!(observe(&m, &f).tracks[0].mapping, Mapping::Missing);
        }
    }

    #[test]
    fn video_zxx_agreement_cannot_win_a_contested_edge_in_either_direction() {
        let (mut m, mut f) = bt709_hevc();
        m["tracks"][0]["properties"]["language"] = json!("zXx");
        f["streams"][0]["tags"]["language"] = json!("ZXX");
        let mut rival = m["tracks"][0].clone();
        rival["id"] = json!(4);
        rival["properties"]["uid"] = json!(43);
        rival["properties"]["language"] = json!("und");
        m["tracks"].as_array_mut().unwrap().push(rival);
        assert_eq!(
            observe(&m, &f).tracks[0].mapping,
            Mapping::Ambiguous {
                global_indices: vec![8]
            }
        );
        m["tracks"].as_array_mut().unwrap().pop();
        m["tracks"][0]["properties"]["language_ietf"] = json!("ZxX");
        let mut rival = f["streams"][0].clone();
        rival["index"] = json!(10);
        rival["tags"].as_object_mut().unwrap().remove("language");
        f["streams"].as_array_mut().unwrap().push(rival);
        assert_eq!(
            observe(&m, &f).tracks[0].mapping,
            Mapping::Ambiguous {
                global_indices: vec![8, 10]
            }
        );
    }

    #[test]
    fn colour_and_chapter_discrepancies_are_not_preservation_proofs() {
        let (mut m, mut f) = roots(
            json!([{"id":2,"type":"video","properties":{"uid":3,"codec_id":"V_AV1","color_transfer_characteristics":16}}]),
            json!([{"index":8,"codec_type":"video","codec_name":"av1","disposition":{"attached_pic":0},"color_transfer":"bt709"}]),
        );
        let inv = observe(&m, &f);
        assert_eq!(inv.tracks[0].mapping, Mapping::Conflict);
        f["streams"][0]["color_transfer"] = json!("smpte2084");
        let inv = observe(&m, &f);
        assert_eq!(inv.blockers, []);
        assert!(!inv.streams[0].ffprobe.0.contains_key("side_data_list"));
        m["chapters"] = json!([{"num_entries":1}]);
        assert!(has(
            &observe(&m, &f),
            BlockerCode::Conflict,
            "mkvmerge.chapters"
        ));
    }

    #[test]
    fn diagnostics_and_auxiliary_coverage_fail_closed() {
        let (m, f) = pair();
        for (key, value) in [
            ("warnings", json!(["diagnostic"])),
            ("errors", json!(null)),
            ("chapters", json!([null])),
            ("attachments", json!({})),
            ("global_tags", json!(false)),
            ("track_tags", json!("")),
        ] {
            let mut m = m.clone();
            m[key] = value;
            assert!(has(
                &observe(&m, &f),
                BlockerCode::MissingEvidence,
                &format!("mkvmerge.{key}")
            ));
        }
        let mut m = m;
        m.as_object_mut().unwrap().remove("chapters");
        let mut f = f;
        f.as_object_mut().unwrap().remove("chapters");
        f["format"]["nb_streams"] = json!(7);
        let inv = observe(&m, &f);
        assert!(has(&inv, BlockerCode::MissingEvidence, "ffprobe.chapters"));
        assert!(has(&inv, BlockerCode::MissingEvidence, "mkvmerge.chapters"));
        assert!(has(
            &inv,
            BlockerCode::Conflict,
            "ffprobe.format.nb_streams"
        ));
        for (name, kind) in [("data", TrackKind::Data), ("future", TrackKind::Other)] {
            let (m, mut f) = pair();
            f["streams"]
                .as_array_mut()
                .unwrap()
                .push(json!({"index":6,"codec_type":name,"codec_name":"bin_data"}));
            let inv = observe(&m, &f);
            assert_eq!(inv.streams[1].kind, kind);
            assert!(has(
                &inv,
                BlockerCode::UnprovenMapping,
                "ffprobe.streams[1]"
            ));
        }
        let (mut m, f) = pair();
        m["attachments"] = json!([{"file_name":"unreported.ttf"}]);
        assert!(has(
            &observe(&m, &f),
            BlockerCode::Conflict,
            "mkvmerge.attachments"
        ));
    }
    #[test]
    fn only_metadata_from_same_source_and_valid_main_rows() {
        let (m, f) = pair();
        let mt = m.to_string();
        let ft = f.to_string();
        let other = SourceIdentity { size: 43, ..SOURCE };
        assert_eq!(
            build_inventory(
                capture(&mt),
                Capture {
                    json: &ft,
                    source: &other
                }
            ),
            Err(InventoryError::SourceMismatch)
        );
        for s in [
            "{",
            "[]",
            "{}",
            "{\"tracks\":{}}",
            "{\"tracks\":[false]}",
            r#"{"tracks":[{"properties":{"uid":9,"\u0075id":10}}]}"#,
        ] {
            assert_eq!(
                build_inventory(capture(s), capture(&ft)),
                Err(InventoryError::InvalidMkvmerge)
            );
        }
        for s in [
            "{",
            "[]",
            "{}",
            "{\"streams\":{}}",
            "{\"streams\":[false]}",
            r#"{"streams":[],"streams":[]}"#,
        ] {
            assert_eq!(
                build_inventory(capture(&mt), capture(s)),
                Err(InventoryError::InvalidFfprobe)
            );
        }
        let mut other = m.clone();
        other["container"]["type"] = json!("WebM");
        assert_eq!(
            build_inventory(capture(&other.to_string()), capture(&ft)),
            Err(InventoryError::OutOfScope)
        );
        for field in [
            "frames",
            "packets",
            "packets_and_frames",
            "transcript",
            "samples",
            "embeddings",
            "predictions",
        ] {
            let mut probe = f.clone();
            probe[field] = json!([]);
            assert_eq!(
                build_inventory(capture(&mt), capture(&probe.to_string())),
                Err(InventoryError::ForbiddenPayload)
            );
        }
        let mut probe = f;
        probe["streams"][0]["extradata"] = json!("private");
        assert_eq!(
            build_inventory(capture(&mt), capture(&probe.to_string())),
            Err(InventoryError::ForbiddenPayload)
        );
        let mut mkv = m;
        mkv["attachments"] = json!([{"data":"private"}]);
        assert_eq!(
            build_inventory(capture(&mkv.to_string()), capture(&ft)),
            Err(InventoryError::ForbiddenPayload)
        );
    }
}
