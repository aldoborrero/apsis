"""Differential controls for the lab. No production paths or external downloads."""

import argparse
import hashlib
from pathlib import Path
import tempfile

from measure import HEADER, INFO, LAB, TRACKS, VARIANTS, build, element, observe, size

CLUSTER = bytes.fromhex("1f43b67580")
VOID = bytes.fromhex("ec80")
BASE = INFO + TRACKS + CLUSTER


def document(body):
    return HEADER + bytes.fromhex("18538067") + size(len(body)) + body


def verify(tmp, path, status, *, original=None):
    results = [observe(tmp / variant / "timing", path)[1:] for variant in VARIANTS]
    ref, stream, grouped, engine = results
    assert stream == grouped == engine, results
    assert grouped[0] == status, (path.name, results)
    if original is None:
        assert ref == grouped, (path.name, results)
    else:
        assert ref[0] == original, (path.name, results)
    return grouped[1]


def controls(tmp):
    path = tmp / "synthetic.mkv"

    def check(body, outcome="ok", **kw):
        path.write_bytes(document(body))
        return verify(tmp, path, outcome, **kw)

    # The same semantics must survive every finite size width, including
    # the 1-byte ID and size path where no trailing read is necessary.
    expected = check(BASE)
    for width in range(1, 9):
        zero = (1 << (7 * width)).to_bytes(width, "big")
        assert check(BASE + b"\xec" + zero) == expected
        assert check(BASE + bytes.fromhex("1f43b675") + zero) == expected
        check(
            BASE + b"\xec" + ((1 << (7 * width + 1)) - 1).to_bytes(width, "big"),
            "UnsupportedLayout",
        )
    for suffix in [
        INFO,
        TRACKS,
        b"\x00",
        b"\xec",
        b"\xec\x00",
        b"\xec\x81",
        b"\x1f\x43",
        b"\x1f\x43\xb6\x75\x01",
        b"\x08\x01\x02\x03\x04\x80",
    ]:
        check(BASE + suffix, "UnsupportedLayout")
    for body in [INFO + TRACKS, TRACKS + CLUSTER, INFO + CLUSTER]:
        check(body, "UnsupportedLayout")
    # SeekHead's contents cannot substitute for walking the rest of the parent.
    head = element("114d9b74", b"\x00")
    assert check(head + BASE) == expected
    check(head + BASE + head + head, "UnsupportedLayout")
    for duplicate in [INFO, TRACKS]:
        check(
            head + BASE + CLUSTER * 4096 + duplicate,
            "UnsupportedLayout",
            original="Limit",
        )
    check(BASE + CLUSTER * 4096 + b"\xec\x81", "UnsupportedLayout", original="Limit")
    # Do not collapse absent, zero-length, padded or explicit language fields.
    digests = set()
    for fields in [
        b"",
        element("22b59c", b""),
        element("22b59c", b"\x00"),
        element("22b59c", b"eng"),
        element("22b59c", b"eng") + element("22b59d", b"es-ES"),
    ]:
        entry = element("ae", bytes.fromhex("d7810173c58101838102") + fields)
        digests.add(check(INFO + element("1654ae6b", entry) + CLUSTER))
    assert len(digests) == 5
    # Each limit is reached independently. Header bytes: Info and Tracks
    # contribute 5 each; 60,000 wide clusters contribute 720,000 bytes.
    for delta in (-1, 0, 1):
        for body, reason in [
            (INFO + TRACKS + CLUSTER * (64000 + delta), "ClusterLimit"),
            (BASE + VOID * (4094 + delta), "MetadataLimit"),
            (INFO + TRACKS + CLUSTER * 64000 + VOID * (1534 + delta), "TotalLimit"),
            (
                INFO
                + TRACKS
                + (CLUSTER[:-1] + size(0)) * 60000
                + VOID * 441
                + b"\xec"
                + (1 << (7 * (3 + delta))).to_bytes(3 + delta, "big"),
                "HeaderByteLimit",
            ),
        ]:
            reference = None if reason == "MetadataLimit" and delta == -1 else "Limit"
            digest = check(body, reason if delta > 0 else "ok", original=reference)
            if delta <= 0:
                assert digest == expected
    print(
        "Synthetic controls passed: widths, truncation, duplicate singletons, language forms, four independent limits."
    )


def historical(tmp, corpus):
    entries = (LAB / "fixtures.sha256").read_text().splitlines()
    assert len(entries) == 15
    for line in entries:
        digest, name = line.split()
        path = corpus / name
        with path.open("rb") as f:
            assert hashlib.file_digest(f, "sha256").hexdigest() == digest, name
        rejected = path.stem in {"live", "test4", "truncated-header", "truncated-tail"}
        result = "UnsupportedLayout" if rejected else "ok"
        evidence = verify(tmp, path, result)
        print(path.stem, result, evidence)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--corpus",
        type=Path,
        help="optional directory with the 15 pinned test fixtures",
    )
    args = parser.parse_args()
    if not __debug__:
        raise RuntimeError("run Python without -O")
    with tempfile.TemporaryDirectory(prefix="apsis-check-") as d:
        tmp = Path(d)
        for variant in VARIANTS:
            build(tmp / variant, variant)
        controls(tmp)
        if args.corpus:
            historical(tmp, args.corpus)


if __name__ == "__main__":
    main()
