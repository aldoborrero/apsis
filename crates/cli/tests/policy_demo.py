"""Opt-in, offline Linux smoke test: generate the only input in a private tempdir.

Usage: python3 -IB crates/cli/tests/policy_demo.py /path/to/apsis
Requires trusted ffmpeg (lavfi, ffv1, aac), mkvmerge and ffprobe on PATH.
"""

import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


POLICY = Path(__file__).resolve().parents[3] / "examples/unmanic/apsis.toml"
BINARY = Path(sys.argv[1]).resolve()
IDS = {"anime", "documentaries", "kids", "movies", "tv"}


def query(root, *args, exit_code=0):
    out = subprocess.run([BINARY, "policy", *args], cwd=root,
                         stdin=subprocess.DEVNULL, capture_output=True, timeout=70)
    assert out.returncode == exit_code and not out.stderr, (out.returncode, out.stdout)
    assert len(out.stdout) <= 1024**2 and out.stdout.count(b"\n") == 1
    assert not any(token in out.stdout for token in
                   (b"PRIVATE_", b"ffv1", b"bt709", os.fsencode(root), "Inglés".encode()))
    response = json.loads(out.stdout)
    assert response["schema_version"] == 1 and response["command"] == "policy"
    assert response["ok"] is (exit_code == 0)
    return response["result" if exit_code == 0 else "error"]


def smoke(root):
    # Config transport must not wait for a FIFO writer. The test process itself
    # has a deadline; it never creates the other end or relaxes the reader.
    os.mkfifo(root / "pipe", 0o600)
    assert query(root, "validate", "--config", "pipe", exit_code=4)["code"] == "policy_read"
    valid = query(root, "validate", "--config", POLICY)
    assert valid["status"] == "valid" and valid["libraries"] == {k: k for k in IDS}

    (root / "subs.srt").write_text("1\n00:00:00,000 --> 00:00:00,500\nPRIVATE_CUE\n")
    for cmd in [
        ["ffmpeg", "-nostdin", "-v", "error", "-threads", "1", "-filter_threads", "1",
         "-f", "lavfi", "-i", "color=c=black:s=64x64:r=2:d=1", "-f", "lavfi",
         "-i", "anullsrc=r=48000:cl=stereo:d=1", "-c:v", "ffv1", "-threads:v", "1",
         "-color_trc", "bt709", "-c:a", "aac", "-threads:a", "1", "av.mkv"],
        ["mkvmerge", "--quiet", "-o", "PRIVATE_FINAL.mkv", "--language", "1:en",
         "av.mkv", "--language", "0:en", "subs.srt"],
    ]:
        subprocess.run(cmd, check=True, cwd=root, stdin=subprocess.DEVNULL, timeout=30)

    media = root / "PRIVATE_FINAL.mkv"
    def fingerprint():
        m = media.stat()
        return (m.st_dev, m.st_ino, m.st_size, m.st_ctime_ns, m.st_mtime_ns,
                hashlib.sha256(media.read_bytes()).digest())

    before, names = fingerprint(), set(root.iterdir())
    sources = set()
    for library in sorted(IDS):
        result = query(root, "explain", "--config", POLICY, "--library", library, "--", media)
        assert result["status"] == "review", result
        e = result["explanation"]
        assert e["status"] == "advisory" and e["reviews"] and e["blocker"] is None
        assert e["profile"] == e["library"] == library and e["revision"] == valid["revision"]
        assert e["lineage"] == (["base", "tv", "kids"] if library == "kids" else ["base", library])
        assert e["defaults"]["audio_order"] == ("anime" if library == "anime" else "base")
        assert isinstance(e["source"], str) and len(e["source"]) == 64
        sources.add(e["source"])
        for rule in ("hdr", "full_language_only"):
            assert any(row["rule"] == rule and row["predicate"] == "indeterminate"
                       for row in e["rows"]), (library, rule, e)
        plan = query(root, "plan", "--config", POLICY, "--library", library, "--", media)
        assert plan["plan_version"] == 1 and plan["status"] == "review", plan
        assert plan["operation"] is None and plan["capability"] == "unverified", plan
        assert plan["source"] == e["source"] and plan["revision"] == valid["revision"]
        assert plan["library"] == plan["profile"] == library and plan["reviews"] == e["reviews"]
        print(json.dumps({"library": library, "status": result["status"], "revision": e["revision"],
                          "rows": len(e["rows"]), "reviews": len(e["reviews"]),
                          "trace_bytes": e["trace_bytes"]}, separators=(",", ":")))
    assert len(sources) == 1 and fingerprint() == before and set(root.iterdir()) == names
    print("Five explanations and five advisory plans, one unchanged physical fixture; no sidecars.")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="apsis-policy-demo-") as temp:
        smoke(Path(temp))
