"""Read-only Matroska evidence. Nothing here opens a media file for writing."""

import json
import os
import re
import subprocess
from collections import Counter, defaultdict
from io import BytesIO

from .review import canonical_code, language_evidence
from .ugiat import Failure, identity, require


class ProbeBlocked(ValueError):
    """Known media diagnostic. No inventory or executable plan is available."""


class OutOfScope(ValueError):
    pass


def _vint(source, *, size=False):
    first = source.read(1)
    if not first or not first[0]:
        raise ValueError("invalid EBML integer")
    width = 9 - first[0].bit_length()
    tail = source.read(width - 1)
    if len(tail) != width - 1 or (not size and width > 4):
        raise ValueError("invalid EBML width")
    value = int.from_bytes(first + tail, "big")
    if size:
        marker = 1 << (7 * width)
        value -= marker
        if value == marker - 1:
            return None
    return value


def _elements(source, end):
    while source.tell() < end:
        key = _vint(source)
        size = _vint(source, size=True)
        if size is None and key != 0x18538067:
            raise ValueError("unbounded EBML element")
        stop = end if size is None else source.tell() + size
        if stop > end or source.tell() > stop:
            raise ValueError("truncated EBML element")
        yield key, stop
        source.seek(stop)


# Preserve ordered, repeated elements (including unknown values) losslessly.
# Parse only metadata masters; never scan clusters or read attachment payloads.
_MASTERS = {0x7373, 0x63C0, 0x67C8, 0x45B9, 0xB6, 0x8F, 0x80, 0x6944, 0x6911}
_LINKS = {0x3CB923, 0x3EB923, 0x3E83BB, 0x3C83AB, 0x4444, 0x6E67, 0x6EBC}


def _tree(raw, links, depth=0):
    if depth > 24:
        raise ValueError("metadata nesting limit")
    source = BytesIO(raw)
    entries = []
    for key, stop in _elements(source, len(raw)):
        value = source.read(stop - source.tell())
        if key in _LINKS:
            links.append((key, value.hex()))
        entries.append(
            (key, _tree(value, links, depth + 1) if key in _MASTERS else value.hex())
        )
    return entries


def _track_headers(source, end):
    # Tools can synthesize English for an absent language. Keep presence
    # evidence and original TrackEntry order independently of probe defaults.
    for key, stop in _elements(source, end):
        if key in (0xEC, 0xBF):
            continue
        if key != 0xAE:
            raise ValueError("unsupported track element")
        fields = {}
        for field, limit in _elements(source, stop):
            if field not in (0x73C5, 0x22B59C, 0x22B59D):
                continue
            size = limit - source.tell()
            if not 0 < size <= 255 or field in fields:
                raise ValueError("invalid track header")
            fields[field] = source.read(size)
        yield {
            "uid": int.from_bytes(fields[0x73C5], "big"),
            "language": 0x22B59C in fields,
            "language_ietf": 0x22B59D in fields,
        }


def read_headers(source):
    """Supplement -J counts with segment info, chapter/edition and tag trees."""
    end = source.seek(0, os.SEEK_END)
    source.seek(0)
    if source.read(4) != bytes.fromhex("1a45dfa3"):
        raise OutOfScope("not_ebml")
    length = _vint(source, size=True)
    if not length or length > 4096:
        raise ValueError("invalid EBML header")
    if [v for k, v in _tree(source.read(length), []) if k == 0x4282] != [
        b"matroska".hex()
    ]:
        raise OutOfScope("not_matroska")
    fields = {0x1549A966: "info", 0x1043A770: "chapters", 0x1254C367: "tags"}
    result = {
        "links": [],
        "info": [],
        "chapters": [],
        "tags": [],
        "unknown": [],
        "tracks": [],
    }
    budget = 8 * 1024 * 1024
    segments = 0
    for key, end_segment in _elements(source, end):
        if key in (0xEC, 0xBF):
            continue
        if key != 0x18538067 or segments:
            raise ValueError("unsupported segment layout")
        segments += 1
        for key, stop in _elements(source, end_segment):
            if key in fields:
                size = stop - source.tell()
                budget -= size
                if budget < 0:
                    raise ValueError("metadata limit")
                result[fields[key]].append(_tree(source.read(size), result["links"]))
            elif key == 0x1654AE6B:
                result["tracks"].extend(_track_headers(source, stop))
            elif key not in (
                0xEC,
                0xBF,
                0x114D9B74,
                0x1F43B675,
                0x1C53BB6B,
                0x1941A469,
            ):
                result["unknown"].append(key)
        # Only a fully parsed, explicitly sized Segment can end before EOF:
        # _elements bounds unknown-size Segments at EOF. Never strip bytes
        # before parsing or tolerate zeroes inside any EBML element list.
        trailing = end - end_segment
        if 0 < trailing <= 4096 and source.read(trailing) == bytes(trailing):
            result["trailing_zero_bytes"] = trailing
            break
    if len(result["info"]) != 1:
        raise ValueError("missing or ambiguous segment info")
    return result


_CODECS = {
    "V_MPEGH/ISO/HEVC": "hevc",
    "V_MPEG4/ISO/AVC": "h264",
    "V_AV1": "av1",
    "V_VP9": "vp9",
    "V_MPEG2": "mpeg2video",
    "A_AAC": "aac",
    "A_AC3": "ac3",
    "A_EAC3": "eac3",
    "A_DTS": "dts",
    "A_FLAC": "flac",
    "A_TRUEHD": "truehd",
    "A_OPUS": "opus",
    "A_VORBIS": "vorbis",
    "A_MPEG/L3": "mp3",
    "S_TEXT/UTF8": "subrip",
    "S_TEXT/ASS": "ass",
    "S_TEXT/SSA": "ssa",
    "S_HDMV/PGS": "hdmv_pgs_subtitle",
    "S_VOBSUB": "dvd_subtitle",
}


def _matches(track, stream):
    p = track["properties"]
    tags = stream.get("tags", {})
    # ffprobe often omits und. Never guess based on position, id or UID.
    return (
        track["type"].removesuffix("s") == stream["codec_type"]
        and _CODECS.get(p["codec_id"]) == stream["codec_name"]
        and p.get("track_name", "") == tags.get("title", "")
        and canonical_code(p.get("language", "und"))
        == canonical_code(tags.get("language", "und"))
        and p.get("audio_channels") == stream.get("channels")
    )


# Compare only dispositions with a direct counterpart in both tools.
_DISPOSITIONS = (
    ("default_track", "default"),
    ("forced_track", "forced"),
    ("flag_hearing_impaired", "hearing_impaired"),
    ("flag_visual_impaired", "visual_impaired"),
    ("flag_commentary", "comment"),
    ("flag_original", "original"),
)


def _disagrees(properties, stream):
    flags = stream.get("disposition", {})
    for key, disposition in _DISPOSITIONS:
        if disposition in flags and flags[disposition] != properties.get(
            key, key == "default_track"
        ):
            return True
    return False


def _unique(values, minimum=0):
    return all(type(i) is int and i >= minimum for i in values) and len(
        set(values)
    ) == len(values)


def _media(streams):
    return [
        s
        for s in streams
        if s["codec_type"] != "attachment"
        and not s.get("disposition", {}).get("attached_pic")
    ]


def assemble(mkv, ff, headers):
    container = mkv["container"]
    if container.get("type") != "Matroska" or "matroska" not in ff["format"][
        "format_name"
    ].split(","):
        raise OutOfScope("not_matroska")
    if (
        not container["recognized"]
        or not container["supported"]
        or mkv.get("errors")
        or mkv.get("warnings")
    ):
        raise ValueError("incomplete identification")
    tracks = mkv["tracks"]
    streams = ff["streams"]
    if not (
        _unique([t["properties"]["uid"] for t in tracks], 1)
        and _unique([t["id"] for t in tracks])
        and _unique([s["index"] for s in streams])
    ):
        raise ValueError("invalid track identities")
    blockers = []
    if [t["uid"] for t in headers["tracks"]] != [
        t["properties"]["uid"] for t in tracks
    ]:
        blockers.append("track_identity_disagreement")
    if not isinstance(mkv.get("attachments"), list):
        blockers.append("missing_attachments_inventory")
    if headers["links"]:
        blockers.append("linked_segment")
    if headers["unknown"]:
        blockers.append("unknown_segment_elements")
    for field in ("chapters", "tags"):
        if (
            mkv["chapters"]
            if field == "chapters"
            else mkv["global_tags"] or mkv["track_tags"]
        ) and not headers[field]:
            blockers.append("missing_" + field)
    mapping = {}
    media = _media(streams)
    if any(not stream.get("codec_name") for stream in media):
        raise ProbeBlocked("unknown_stream_codec")
    for track in tracks:
        matches = [s for s in media if _matches(track, s)]
        if len(matches) == 1:
            uid = track["properties"]["uid"]
            mapping[uid] = matches[0]["index"]
            if _disagrees(track["properties"], matches[0]):
                blockers.append(f"flag_disagreement:{uid}")
    if (
        len(mapping) != len(tracks)
        or set(mapping.values()) != {s["index"] for s in media}
        or len(media) != len(tracks)
    ):
        blockers.append("unproven_stream_mapping")
    return {
        "mkv": mkv,
        "ffprobe": ff,
        "headers": headers,
        "mapping": mapping,
        "blockers": blockers,
        "unverified": ["payloads", "cue_coverage", "attachment_hashes"],
    }


def _check_group_flags(properties, streams):
    # Do not choose an assignment. The observed flag combinations must still
    # be consistent as a multiset (e.g. one default and one non-default dub).
    flags = [s.get("disposition", {}) for s in streams]
    fields = [
        (key, name) for key, name in _DISPOSITIONS if any(name in f for f in flags)
    ]
    expected = Counter(
        tuple(p.get(k, k == "default_track") for k, _ in fields) for p in properties
    )
    observed = Counter(tuple(f.get(name) for _, name in fields) for f in flags)
    require(expected == observed, "group_flag_disagreement")


def linguistic_mapping(inventory):
    """Prove isolated candidate groups for read-only subtitle evidence only.

    Never complete or alter the planner's partial mapping. Each eligible track
    must be a singleton in both directions. Remaining groups must be disjoint,
    balanced, fully connected and account for every other media stream.
    """
    mkv, ff = inventory["mkv"], inventory["ffprobe"]
    require(
        inventory["blockers"] in ([], ["unproven_stream_mapping"]),
        "incomplete_inventory",
    )
    try:
        checked = assemble(mkv, ff, inventory["headers"])
    except (ValueError, KeyError, TypeError) as exc:
        raise Failure("invalid_inventory") from exc
    require(checked["blockers"] == inventory["blockers"], "incomplete_inventory")
    mapping = checked["mapping"]
    used = set(mapping.values())
    require(
        mapping == inventory["mapping"] and len(used) == len(mapping),
        "ambiguous_mapping",
    )
    streams = ff["streams"]
    require(
        [s["index"] for s in streams] == list(range(len(streams))), "ambiguous_indices"
    )
    count = ff["format"].get("nb_streams")
    if count is not None or checked["blockers"]:
        require(type(count) is int and count == len(streams), "incomplete_inventory")
    tracks = mkv["tracks"]
    if checked["blockers"]:
        media = _media(streams)
        require(
            len(media) == len(tracks)
            and len(streams) - len(media) == len(mkv["attachments"]),
            "incomplete_inventory",
        )
        groups = defaultdict(list)
        for track in tracks:
            p = track["properties"]
            if p["uid"] in mapping:
                continue
            if track["type"] == "subtitles":
                # Require a recognized ISO 639-2 code with a consistent
                # two-letter non-Spanish equivalent, not merely "not spa".
                legacy = p.get("language", "")
                lang = language_evidence(p)["language"]
                require(
                    len(legacy) == 3
                    and len(lang) == 2
                    and lang != "es"
                    and canonical_code(legacy) == lang,
                    "ambiguous_subtitle",
                )
            else:
                require(track["type"] == "audio", "ambiguous_mapping")
            candidates = tuple(s["index"] for s in media if _matches(track, s))
            require(len(candidates) > 1, "incomplete_inventory")
            groups[candidates].append(p)
        require(groups, "ambiguous_mapping")
        for indices, properties in groups.items():
            require(
                len(indices) == len(properties) and used.isdisjoint(indices),
                "ambiguous_mapping",
            )
            _check_group_flags(properties, [streams[i] for i in indices])
            used.update(indices)
        require(used == {s["index"] for s in media}, "incomplete_inventory")
    return {
        mapping[t["properties"]["uid"]]: t["properties"]
        for t in tracks
        if t["type"] == "subtitles" and t["properties"]["uid"] in mapping
    }


def tool_env():
    # MKVToolNix 82 may silently truncate -J output under the C locale.
    env = os.environ.copy()
    env.pop("FFREPORT", None)
    env.update(LANG="C.UTF-8", LC_ALL="C.UTF-8")
    return env


def _probe(argv, pass_fds=()):
    result = subprocess.run(
        argv,
        pass_fds=pass_fds,
        capture_output=True,
        check=True,
        timeout=120,
        stdin=subprocess.DEVNULL,
        env=tool_env(),
    )
    if result.stderr.strip():
        if "-show_streams" in argv and re.fullmatch(
            rb"\[mp3float @ 0x[0-9a-fA-F]+\] Header missing", result.stderr.strip()
        ):
            raise ProbeBlocked("mp3_header_missing")
        raise ValueError("probe diagnostics")
    return json.loads(result.stdout)


def inventory_file(path, ffprobe, *, for_execution=False, source_fd=None):
    path = os.path.abspath(path)
    # The Linux shadow sweep pins a regular input via openat(O_NOFOLLOW).
    # Probe that descriptor, not a pathname that another process can replace.
    target = path if source_fd is None else f"/proc/self/fd/{source_fd}"
    inherited = () if source_fd is None else (source_fd,)
    with open(target, "rb") as source:
        before = os.fstat(source.fileno())
        headers = read_headers(source)
        if for_execution and headers.get("trailing_zero_bytes"):
            raise ValueError("trailing_zero_padding: preview only")
        mkv = _probe(["mkvmerge", "-J", target], inherited)
        ff = _probe(
            [
                ffprobe,
                "-v",
                "error",
                "-protocol_whitelist",
                "file",
                "-show_format",
                "-show_streams",
                "-show_chapters",
                "-of",
                "json",
                target,
            ],
            inherited,
        )
        after = os.stat(path)
        if identity(before) != identity(after):
            raise ValueError("source changed during inventory")
    return dict(assemble(mkv, ff, headers), source_identity=identity(before))
