"""Opt-in Linux batch evaluator. Not imported by the plugin. See MKV_NORMALIZATION.md."""

import argparse
import hashlib
import html
import json
import math
import os
import re
import resource
import selectors
import stat
import subprocess
import sys
import secrets
import time
from contextlib import ExitStack
from pathlib import Path

from _engine import ugiat
from _engine.review import spanish_text_hint
from _engine.ugiat import Failure, require, windows, aggregate, scores, cache_path

MAX_TRACKS = 1024


def tool(argv, *, source, pipes=(), data=None, timeout=30, limit=512 * 1024):
    """Bound every pipe while concurrently draining multiple subtitle outputs."""
    env = dict(os.environ, LANG="C.UTF-8", LC_ALL="C.UTF-8")
    env.pop("FFREPORT", None)
    with (
        selectors.DefaultSelector() as selector,
        subprocess.Popen(
            argv,
            env=env,
            stdin=subprocess.PIPE if data else subprocess.DEVNULL,
            stdout=subprocess.DEVNULL if pipes else subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            pass_fds=(source, *(w.fileno() for _, w in pipes)),
        ) as proc,
    ):
        try:
            deadline = time.monotonic() + timeout
            outputs = []
            for reader, writer in pipes or [(proc.stdout, None)]:
                if writer:
                    writer.close()
                outputs.append(bytearray())
                selector.register(reader, selectors.EVENT_READ, outputs[-1])
            if data:
                data = memoryview(data)
                selector.register(proc.stdin, selectors.EVENT_WRITE)
            while selector.get_map():
                remaining = deadline - time.monotonic()
                require(remaining > 0, "tool_timeout")
                events = selector.select(remaining)
                require(events, "tool_timeout")
                for key, event in events:
                    if event == selectors.EVENT_WRITE:
                        data = data[os.write(key.fd, data[:4096]) :]
                        if not data:
                            selector.unregister(key.fileobj)
                            proc.stdin.close()
                    else:
                        chunk = os.read(key.fd, 65536)
                        if not chunk:
                            selector.unregister(key.fileobj)
                        key.data.extend(chunk)
                        require(len(key.data) <= limit, "output_limit")
            require(
                proc.wait(timeout=max(0, deadline - time.monotonic())) == 0,
                "tool_failed",
            )
            # Decode each subtitle pipe independently in sample().
            return outputs if pipes else [out.decode("utf-8") for out in outputs]
        finally:
            if proc.poll() is None:
                proc.kill()


def signature(st):
    return [st.st_ino, st.st_size, st.st_mtime_ns]


def check_source(row, opened=None):
    st = os.lstat(row["path"])
    require(stat.S_ISREG(st.st_mode) and signature(st) == row["sig"], "source_changed")
    identity = ugiat.identity(st)
    if opened is not None:
        require(identity == opened, "source_changed")
    return identity


def probe(fd, indices):
    (raw,) = tool(
        [
            "ffprobe",
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-f",
            "matroska",
            "-select_streams",
            "s",
            "-show_entries",
            "format=duration:stream=codec_name:stream_tags=language",
            "-of",
            "json",
            f"/proc/self/fd/{fd}",
        ],
        source=fd,
    )
    info = json.loads(raw)
    seconds = float(info["format"]["duration"])
    require(math.isfinite(seconds) and 4 <= seconds <= 86400, "bad_duration")
    streams = info["streams"]
    for i in indices:
        require(i < len(streams), "missing_index")
        stream = streams[i]
        require(stream.get("codec_name") in ("subrip", "ass"), "unsupported_codec")
        language = stream.get("tags", {}).get("language", "").lower()
        require(language.split("-")[0] in ("es", "spa"), "not_spanish")
    return seconds


def extract(fd, indices, start, width, *, full=False):
    argv = [
        "ffmpeg",
        "-nostdin",
        "-hide_banner",
        "-v",
        "error",
        "-xerror",
        "-protocol_whitelist",
        "file",
        "-hwaccel",
        "none",
        *(
            []
            if full
            else ["-copyts", "-start_at_zero", "-ss", str(start), "-t", str(width)]
        ),
        "-f",
        "matroska",
        "-i",
        f"/proc/self/fd/{fd}",
    ]
    with ExitStack() as stack:
        pipes = []
        for index in indices:
            r, w = os.pipe()
            reader = stack.enter_context(os.fdopen(r, "rb"))
            writer = stack.enter_context(os.fdopen(w, "wb"))
            pipes.append((reader, writer))
            argv += [
                "-map",
                f"0:s:{index}",
                *(
                    []
                    if full
                    else ["-to", str(start + width), "-avoid_negative_ts", "disabled"]
                ),
                "-c:s",
                "srt",
                "-f",
                "srt",
                f"pipe:{w}",
            ]
        if full:
            return tool(
                argv, source=fd, pipes=pipes, timeout=240, limit=4 * 1024 * 1024
            )
        return tool(argv, source=fd, pipes=pipes)


_STAMP = r"([0-9]{2,3}:[0-5][0-9]:[0-5][0-9],[0-9]{3})"
_TIMING = re.compile(_STAMP + " --> " + _STAMP + r"(?: X1:\d+ X2:\d+ Y1:\d+ Y2:\d+)?")


def _milliseconds(stamp):
    h, m, s, ms = map(int, re.split("[:,]", stamp))
    return ((h * 60 + m) * 60 + s) * 1000 + ms


def dialogue(srt, start, width, *, full=False):
    lines = []
    number = 0
    continuation = False
    for block in re.split(r"\n(?:[ \t]*\n)+", srt.replace("\r\n", "\n").strip("\n")):
        if not block:
            continue
        parts = block.split("\n", 2)
        if parts[0].isdigit():
            number += 1
            require(len(parts) == 3 and parts[0] == str(number), "invalid_srt")
            stamp = _TIMING.fullmatch(parts[1])
            require(stamp, "invalid_srt")
            begin, end = map(_milliseconds, stamp.groups())
            require(begin < end, "invalid_srt")
            continuation = False
            text = parts[2]
        else:
            # A bare paragraph is only valid between two complete sequential
            # FFmpeg headers. Do not recover orphaned text at either edge.
            require(number and not re.match(r"\s*\d+\s*$", parts[0]), "invalid_srt")
            continuation = True
            text = block
        require(
            text.strip()
            and "\r" not in text
            and "-->" not in text
            and not re.search(r"(?m)^[ \t]*\d+:\d+:\d+", text),
            "invalid_srt",
        )
        # Attribute continuations to the preceding cue, including pre-roll.
        if start * 1000 <= begin < (start + width) * 1000:
            lines.append(re.sub(r"<[^>]*>|\{[^}]*\}", "", html.unescape(text)))
    require(not continuation, "invalid_srt")
    text = re.sub(r"[\r\n]|\\[nN]", " ", " ".join(lines))
    return text if full else text[:3000]


def normalize(text):
    text = re.sub(r"https?://\S+|www\.\S+|\S+@\S+", " ", text)
    return [w.lower() for w in re.findall(r"[^\W\d_]+", text) if not w[0].isupper()]


def predict(model, lines):
    (raw,) = tool(
        ["fasttext", "predict-prob", f"/proc/self/fd/{model}", "-", "2"],
        source=model,
        data=("\n".join(lines) + "\n").encode(),
        timeout=120,
    )
    rows = raw.splitlines()
    require(len(rows) == len(lines), "prediction_count")
    results = []
    for row in rows:
        fields = row.split()
        require(
            len(fields) == 4 and all(s.startswith("__label__") for s in fields[::2]),
            "invalid_labels",
        )
        results.append(scores({fields[i][9:]: float(fields[i + 1]) for i in (0, 2)}))
    return results


def cache_read(path, spans):
    if not path or not path.exists():
        return None
    try:
        st = path.lstat()
        if not stat.S_ISREG(st.st_mode) or st.st_size > 4096:
            return None
        return ugiat.decode(path.read_bytes(), path.stem, spans)
    except (KeyError, ValueError, TypeError, AttributeError, Failure):
        return None


def cache_write(path, result, secret):
    payload = dict(result, key=path.stem)
    with ExitStack() as stack:
        if secret:
            directory = stack.enter_context(ugiat.private_directory(path.parent))
            payload = ugiat.authenticated(payload, secret)
        else:
            directory = os.open(path.parent, os.O_DIRECTORY | os.O_NOFOLLOW | os.O_PATH)
            stack.callback(os.close, directory)
        tmp = secrets.token_hex(16) + ".tmp"
        fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600, dir_fd=directory)
        try:
            with os.fdopen(fd, "wb") as stream:
                stream.write(ugiat.encode(payload))
            os.replace(tmp, path.name, src_dir_fd=directory, dst_dir_fd=directory)
        except BaseException:
            os.unlink(tmp, dir_fd=directory)
            raise


def sample(row, options):
    identity = check_source(row)
    with os.fdopen(
        os.open(row["path"], os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb"
    ) as media:
        fd = media.fileno()
        st = os.fstat(fd)
        require(ugiat.identity(st) == identity, "source_changed")
        bindings = {}
        diagnostics = {}
        if options.secret:
            # Never sign a legacy cache hit. Use the same UID mapping as preview.
            from _engine.inventory import inventory_file

            require(ugiat.source_identity(row["path"]) == identity, "source_changed")
            inventory = inventory_file(row["path"], "ffprobe")
            require(inventory["source_identity"] == identity, "source_changed")
            spans, bindings = ugiat.bindings(
                inventory, row["path"], options.window_seconds
            )
            require(all(i in bindings for i in row["indices"]), "unsupported_track")
            diagnostics = ugiat.mapping_diagnostics(inventory)
        else:
            spans = windows(probe(fd, row["indices"]), options.window_seconds)
        records = {}
        excerpts = {}
        pending = []
        for index in row["indices"]:
            path = cache_path(
                options.cache_dir,
                identity,
                index,
                spans,
                options.window_seconds,
                bindings.get(index),
            )
            if options.secret:
                try:
                    result = ugiat.signed_entry(path, spans, options.secret)
                except Failure as exc:
                    if str(exc) != "missing_or_stale":
                        raise
                    result = None
            else:
                result = cache_read(path, spans)
            if result is None:
                excerpts[index] = []
            records[index] = (
                path,
                result is not None,
                result or {"windows": []},
                diagnostics,
            )
        if excerpts:
            for start, width in spans:
                outputs = extract(fd, list(excerpts), start, width)
                for index, raw in zip(excerpts, outputs, strict=True):
                    if index not in records:
                        continue
                    try:
                        text = dialogue(raw.decode("utf-8"), start, width)
                    except (Failure, UnicodeDecodeError):
                        del records[index]
                        continue
                    excerpts[index].append(text)
            # Queue nothing for a track until all three windows parse.
            for index, texts in excerpts.items():
                if index not in records:
                    continue
                eligible = []
                for (start, width), text in zip(spans, texts, strict=True):
                    tokens = normalize(text)
                    item = dict(
                        start_s=start,
                        duration_s=width,
                        tokens=len(tokens),
                        probabilities=None,
                    )
                    records[index][2]["windows"].append(item)
                    if len(tokens) >= ugiat.MIN_TOKENS:
                        eligible.append(text)
                        pending.append((item, " ".join(tokens)))
                records[index][2]["baseline"] = spanish_text_hint(eligible)
    check_source(row, identity)
    return identity, records, pending


def validate_row(row):
    require(
        isinstance(row, dict) and set(row) == {"row", "path", "sig", "indices"},
        "invalid_row",
    )
    require(
        type(row["row"]) is int
        and isinstance(row["path"], str)
        and os.path.isabs(row["path"]),
        "invalid_row",
    )
    sig, indices = row["sig"], row["indices"]
    require(
        isinstance(sig, list) and len(sig) == 3 and all(type(n) is int for n in sig),
        "invalid_row",
    )
    require(
        isinstance(indices, list)
        and 1 <= len(indices) <= 16
        and all(type(n) is int and n >= 0 for n in indices)
        and len(set(indices)) == len(indices),
        "invalid_row",
    )
    return row


def error(exc):
    return str(exc) if isinstance(exc, Failure) else "evaluation_failed"


def evaluate(rows, options, model, model_ctime):
    jobs, pending = [], []
    for row in rows:
        try:
            identity, records, requests = sample(row, options)
            pending.extend(requests)
            jobs.append((row, identity, records, None))
        except Exception as exc:
            jobs.append((row, None, {}, error(exc)))
    failed = None
    if pending:
        try:
            predictions = predict(model, [line for _, line in pending])
            require(os.fstat(model).st_ctime_ns == model_ctime, "model_changed")
            for (item, _), probabilities in zip(pending, predictions, strict=True):
                item["probabilities"] = probabilities
        except Exception as exc:
            failed = error(exc)
    pending.clear()
    for row, identity, records, problem in jobs:
        if not problem:
            try:
                check_source(row, identity)
            except Exception as exc:
                problem = error(exc)
        for index in row["indices"]:
            base = {"row": row["row"], "index": index}
            try:
                if problem:
                    raise Failure(problem)
                require(index in records, "invalid_srt")
                path, hit, result, diagnostics = records[index]
                if failed and not hit:
                    raise Failure(failed)
                prediction, reason = aggregate(result["windows"])
                if path and not hit:
                    cache_write(path, result, options.secret)
                yield dict(
                    base,
                    status="ok",
                    prediction=prediction,
                    reason=reason,
                    cache_hit=hit,
                    **diagnostics,
                    **result,
                )
            except Exception as exc:
                yield dict(base, status="error", error=error(exc))


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sample", type=Path, required=True)
    parser.add_argument("--model", type=Path, required=True)
    parser.add_argument("--cache-dir", type=Path)
    parser.add_argument(
        "--cache-key-file",
        type=Path,
        help="Authenticated preview cache; requires a pre-created private --cache-dir and a 32-byte key file",
    )
    parser.add_argument("--window-seconds", type=int, default=180)
    options = parser.parse_args(argv)
    try:
        require(1 <= options.window_seconds <= 600, "bad_window")
        options.secret = None
        if options.cache_key_file:
            require(options.cache_dir, "missing_cache_directory")
            options.secret = ugiat.read_secret(options.cache_key_file)
            with ugiat.private_directory(options.cache_dir):
                pass
        elif options.cache_dir:
            directory = options.cache_dir
            directory.mkdir(mode=0o700, exist_ok=True)
            st = directory.lstat()
            require(
                stat.S_ISDIR(st.st_mode)
                and st.st_uid == os.geteuid()
                and not st.st_mode & 0o077,
                "unsafe_cache",
            )
        rows = []
        total = 0
        with options.sample.open("rb") as source:
            while line := source.readline(65537):
                require(len(line) <= 65536, "row_limit")
                row = validate_row(json.loads(line))
                total += len(row["indices"])
                require(total <= MAX_TRACKS, "batch_limit")
                rows.append(row)
        require(rows, "empty_sample")
        require(len({row["row"] for row in rows}) == len(rows), "duplicate_row")
        with options.model.open("rb") as model:
            model_stat = os.fstat(model.fileno())
            require(stat.S_ISREG(model_stat.st_mode), "invalid_model")
            require(
                hashlib.file_digest(model, "sha256").hexdigest() == ugiat.MODEL_SHA,
                "model_hash",
            )
            failed = False
            for report in evaluate(
                rows, options, model.fileno(), model_stat.st_ctime_ns
            ):
                print(json.dumps(report, allow_nan=False), flush=True)
                failed |= report["status"] == "error"
            return int(failed)
    except Exception as exc:
        print(error(exc), file=sys.stderr)
        return 2


if __name__ == "__main__":
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    sys.exit(main())
