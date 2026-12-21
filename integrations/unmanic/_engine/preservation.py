"""Strict proof for small, single-segment MKVToolNix fixtures, not a general demuxer."""

from hashlib import sha256
from io import BytesIO

from .inventory import _elements, _vint
from .normalization import plan_normalization


LIMIT = 4 * 1024 * 1024


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def _children(raw):
    stream = BytesIO(raw)
    for key, end in _elements(stream, len(raw)):
        if key != 0xEC:  # Void padding
            yield key, stream.read(end - stream.tell())


def _fields(raw):
    fields = {}
    for key, value in _children(raw):
        require(key not in fields, "duplicate EBML field")
        fields[key] = value
    return fields


def _blocks(cluster, numbers, packets):
    # Compare even the bytes that ffprobe may not expose (CC, block additions,
    # lacing, duration, relative timestamps). Only TrackNumber may be remapped.
    timestamp = None
    for key, value in _children(cluster):
        if key == 0xE7:
            require(timestamp is None, "duplicate cluster timestamp")
            timestamp = value
            continue
        require(timestamp and key in (0xA3, 0xA0), "unsupported cluster")
        extras = _fields(value) if key == 0xA0 else {}
        stream = BytesIO(extras.pop(0xA1) if key == 0xA0 else value)
        number = _vint(stream, size=True)
        payload = stream.read()
        require(number in numbers and len(payload) > 3, "invalid block")
        packets[numbers[number]].append(
            (timestamp, key, extras, sha256(payload).digest())
        )


def _raw_manifest(path, tracks, title):
    with path.open("rb") as source:
        raw = source.read(LIMIT + 1)
    require(len(raw) <= LIMIT, "fixture size limit")
    header, segment = _children(raw)
    require(header[0] == 0x1A45DFA3 and segment[0] == 0x18538067, "invalid layout")
    fields = {}
    numbers, properties, packets = {}, {}, {}
    for key, data in _children(segment[1]):
        if key in (0x114D9B74, 0x1C53BB6B):  # SeekHead and Cues offsets change
            continue
        if key == 0x1F43B675:
            _blocks(data, numbers, packets)
            continue
        require(key not in fields, "duplicate segment element")
        if key == 0x1549A966:
            info = _fields(data)
            require(info.pop(0x7BA9, b"").decode() == title, "segment title mismatch")
            info.pop(0x4461, None)  # DateUTC
            fields[key] = info
        elif key == 0x1654AE6B:
            fields[key] = properties
            for element, entry in _children(data):
                require(element == 0xAE, "unknown track element")
                props = _fields(entry)
                number = int.from_bytes(props.pop(0xD7), "big")
                uid = int.from_bytes(props[0x73C5], "big")
                require(
                    number and number not in numbers and uid not in properties,
                    "duplicate identity",
                )
                numbers[number] = uid
                track = tracks[uid]
                require(
                    props.pop(0x536E, b"").decode() == track["name"], "name mismatch"
                )
                for field, attr in (
                    (0x22B59C, "language"),
                    (0x22B59D, "language_ietf"),
                ):
                    value = props.pop(field).decode() if field in props else None
                    require(value == track[attr], "language mismatch")
                if 0xE0 in props:
                    # mkvpropedit shrinks padded DisplayWidth/Height integers.
                    video = _fields(props[0xE0])
                    for field in (0x54B0, 0x54BA):
                        if field in video:
                            require(1 <= len(video[field]) <= 8, "invalid dimension")
                            video[field] = int.from_bytes(video[field], "big")
                    props[0xE0] = video
                properties[uid] = (
                    props  # includes CodecPrivate, flags and video side data
                )
                packets[uid] = []
        else:
            require(key in (0x1043A770, 0x1254C367, 0x1941A469), "unsupported metadata")
            # Complete chapter, tag and attachment masters including targets,
            # names, MIME types and embedded bytes. No semantic guesses.
            fields[key] = sha256(data).digest()
    require(
        list(properties) == list(tracks) and all(packets.values()), "missing track data"
    )
    return header, fields, packets


def manifest(path, inventory, expected, title):
    require(not inventory["blockers"], "incomplete inventory")
    tracks = {t["uid"]: t for t in expected}
    mkv = inventory["mkv"]
    segment = mkv["container"]["properties"]
    require(
        segment.get("segment_uid") and segment["duration"] > 0,
        "missing segment evidence",
    )
    require(segment.get("title", "") == title, "unexpected title")
    require(
        [t["properties"]["uid"] for t in mkv["tracks"]] == list(tracks),
        "unexpected track order",
    )
    streams = {s["index"]: s for s in inventory["ffprobe"]["streams"]}
    media = {}
    for uid in tracks:
        stream = streams[inventory["mapping"][uid]].copy()
        stream.pop("index")
        tags = stream.pop("tags", {}).copy()
        tags.pop("title", None)
        tags.pop("language", None)
        media[uid] = stream, tags
    return (
        _raw_manifest(path, tracks, title),
        media,
        segment["duration"],
        inventory["ffprobe"]["chapters"],
    )


def validate(path, inventory, proof, desired, profile, facts):
    require(
        manifest(path, inventory, desired["tracks"], desired["title"]) == proof,
        "preservation mismatch",
    )
    repeat = plan_normalization(inventory, profile, facts)
    require(
        repeat["desired"] == desired
        and repeat["classification"] == "noop"
        and not repeat["operations"]
        and not repeat["reasons"],
        "non-convergent candidate",
    )
    return repeat
