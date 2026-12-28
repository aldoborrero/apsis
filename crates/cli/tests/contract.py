"""Black-box JSON v1 suite. All inputs are generated locally; no service or library."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
import unittest

BINARY = Path(sys.argv.pop(1)).resolve()
BASE = '''[profiles.demo.video]
codec = "hevc"
skip_codecs = ["hevc"]
custom_args = ["-report"]
[profiles.demo.audio]
[profiles.demo.subtitles]
[profiles.demo.output]
replace_original = true
'''


def rule(when, key, value):
    return (f'\n[[profiles.demo.rule]]\nwhen = {json.dumps(when)}\n'
            f'set = {{ {json.dumps(key)} = {json.dumps(value)} }}\n')


def video(codec="h264", height=720):
    return dict(index=2, codec_type="video", codec_name=codec, width=1280, height=height)


class Contract(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.media = self.root / "- sample.MKV"
        self.media.write_bytes(b"mock data")
        self.config = self.root / "profiles.toml"
        self.config.write_text(BASE)
        self.bin = self.root / "bin"
        self.bin.mkdir()
        self.fake = self.bin / "ffprobe"
        self.log = self.root / "calls.jsonl"
        self.env = {"PATH": str(self.bin), "LOG": str(self.log), "FFREPORT": "file=report.log"}
        self.metadata([video()])

    def script(self, code):
        self.fake.write_text(f"#!{sys.executable}\n" + '''import json, os, sys, time
assert 'FFREPORT' not in os.environ and not sys.stdin.buffer.read(1)
with open(os.environ['LOG'], 'a') as log:
    print(json.dumps([os.getpid(), sys.argv[1:]]), file=log)
''' + code)
        self.fake.chmod(0o700)

    def metadata(self, streams):
        self.script(f"print({json.dumps({'streams': streams, 'format': {'duration': '2.5'}})!r})")

    def call(self, *args, error=None, exit=0, timeout=5):
        completed = subprocess.run([BINARY, *args], cwd=self.root, env=self.env,
                                   input=b"not for the probe", capture_output=True, timeout=timeout)
        self.assertEqual(completed.returncode, exit, (args, completed.stdout, completed.stderr))
        self.assertTrue(completed.stdout.endswith(b"\n"))
        self.assertEqual(completed.stdout.count(b"\n"), 1)
        obj = json.loads(completed.stdout.decode("utf-8"))
        self.assertEqual(obj["schema_version"], 1)
        self.assertIs(type(obj["schema_version"]), int)
        self.assertIs(obj["ok"], error is None)
        self.assertEqual(obj["command"], args[0] if args and args[0] in ("inspect", "plan") else None)
        if error is not None:
            self.assertNotIn("result", obj)
            self.assertEqual(obj["error"]["code"], error)
            self.assertIsInstance(obj["error"]["message"], str)
            self.assertTrue(obj["error"]["message"])
            return None
        self.assertNotIn("error", obj)
        return obj["result"]

    def plan(self, media=None, **kw):
        return self.call("plan", "--profile", "demo", "--config", self.config, "--", media or self.media, **kw)

    def test_inventory(self):
        title = 'Dialogue "ES"\nsecond line'
        self.metadata([video(), video("hevc", 2160) | {"index": 5},
                       dict(index=9, codec_type="audio", codec_name="aac", channels=2,
                            tags=dict(language="spa", title=title), disposition={"default": 1}),
                       dict(index=10, codec_type="audio"), dict(index=11, codec_type="attachment"),
                       dict(index=14, codec_type="subtitle", codec_name="subrip", disposition={"forced": 1})])
        alias = self.root / "- alias.mp4"
        alias.symlink_to(self.media)
        result = self.call("inspect", "--", alias.name)
        self.assertEqual(result, dict(input=str(self.media), duration=2.5,
            video=dict(index=2, codec="h264", width=1280, height=720, bitrate=0, bit_depth=8, color_transfer=""),
            audio=[dict(index=9, channels=2, codec="aac", language="spa", title=title, is_default=True),
                   dict(index=10, channels=0, codec="", language="", title="", is_default=False)],
            subtitles=[dict(index=14, codec="subrip", title="", language="", is_default=False, forced=True)]))
        _, argv = json.loads(self.log.read_text())  # exactly one child
        self.assertEqual(argv[-2:], ["-i", str(self.media)])
        for k, v in [("-protocol_whitelist", "file"), ("-enable_drefs", "0"), ("-use_absolute_path", "0")]:
            self.assertEqual(argv[argv.index(k) + 1], v)

    def test_rules_and_file_facts(self):
        alias = self.root / "unrelated.mov"
        alias.symlink_to(self.media)
        facts = (f"container == 'mkv' && path == {json.dumps(str(self.media))} "
                 f"&& size == {self.media.stat().st_size} && duration == 2.5")
        self.config.write_text(BASE + '[profiles.broken]\nunknown = 3\n[library]\nunused = true\n[reconcile]\n' +
            rule("video != null && video.height >= 2160", "video.codec", "hevc") +
            rule(f"video != null && video.height >= 2160 && {facts}", "video.codec", "${true ? 'av1' : 'hevc'}"))
        for h, target in [(720, "hevc"), (2160, "av1")]:
            self.metadata([video(height=h)])
            p = self.plan(alias)
            self.assertEqual(set(p), {"input", "profile", "mode", "status", "video", "reasons", "skip_reason"})
            self.assertEqual((p["input"], p["profile"], p["mode"], p["status"], p["skip_reason"]),
                             (str(self.media), "demo", "legacy_preview", "changes_required", None))
            self.assertEqual(p["video"], dict(source_index=2, source_codec="h264", target_codec=target, action="encode"))
            self.assertEqual([(r["code"], r["scope"]) for r in p["reasons"]], [("video_codec_mismatch", "video")])
            self.assertIsInstance(p["reasons"][0]["message"], str)

    def test_noop_and_unsupported(self):
        self.metadata([video("hevc")])
        p = self.plan()
        self.assertEqual((p["status"], p["video"]["action"], p["reasons"], p["skip_reason"]),
                         ("noop", "copy", [], dict(kind="compliant_codec", detail="hevc")))
        self.config.write_text(BASE.replace("custom_args", 'skip_if_resolution_below = "480p"\ncustom_args'))
        self.metadata([video(height=360)])
        p = self.plan()
        self.assertEqual((p["status"], p["skip_reason"]["kind"], p["reasons"][0]["code"]),
                         ("noop", "resolution_below", "video_codec_mismatch"))
        self.metadata([dict(index=1, codec_type="audio")])
        self.config.write_text(BASE + rule("video != null && video.height > 100", "video.codec", "av1"))
        self.assertIsNone(self.call("inspect", self.media)["video"])
        p = self.plan()
        self.assertEqual((p["status"], p["skip_reason"], p["reasons"][0]["code"]), ("unsupported", None, "no_video_stream"))
        self.assertEqual(p["video"], dict(source_index=None, source_codec=None, target_codec="hevc", action="unsupported"))
        self.config.write_text(BASE + rule("video.height > 100", "video.codec", "av1"))
        self.plan(error="override", exit=6)
        self.metadata([video(height=2160)])
        self.config.write_text(BASE + rule("true", "video.bit_depth", "${video.height >= 2160 ? 11 : 8}"))
        self.plan(error="override", exit=6)

    def test_static_errors_never_probe(self):
        for args in [[], ["other"], ["--help"], ["inspect"], ["inspect", "--json", self.media],
                     ["inspect", self.media, self.media], ["plan", "--config", self.config, self.media],
                     ["plan", "--profile", "demo", "--profile", "demo", self.media]]:
            self.call(*args, error="usage", exit=2)
        fifo = self.root / "fifo"
        os.mkfifo(fifo)
        for bad in ["-", "http://example.invalid/a", "file:" + str(self.media), fifo, self.root, "missing", b"bad\xff"]:
            self.call("inspect", bad, error="input", exit=3)
        for conf in ["", "broken[", "[video]", "[profiles.Demo]", "[profiles]\ndemo = []", "[other]\n" + BASE,
                     BASE.replace("custom_args", "typo"), BASE + rule("false", "video.typo", "av1"),
                     BASE + rule("video.height +", "video.codec", "av1"), BASE.ljust(1024**2 + 1)]:
            self.config.write_text(conf)
            self.plan(error="profile", exit=4)
        self.config.write_bytes(b"\xff")
        self.plan(error="profile", exit=4)
        self.config.unlink()
        self.plan(error="profile", exit=4)
        self.config.symlink_to(fifo)
        self.plan(error="profile", exit=4)
        self.assertFalse(self.log.exists())
        self.config.unlink()
        self.config.write_text(BASE.ljust(1024**2))
        self.plan()  # exactly 1 MiB is allowed

    def test_probe_errors(self):
        for raw in [b"{", b"{}", b"[[]]", b'{"streams": {}}', b"\xff", b'{"streams":[]}{}',
                    b'{"streams":[],"format":{"duration":"inf"}}', b'{"streams":[{}]}']:
            self.script(f"sys.stdout.buffer.write({raw!r})")
            self.call("inspect", self.media, error="probe_invalid", exit=5)
        self.script("print('private diagnostic', file=sys.stderr); sys.exit(3)")
        self.call("inspect", self.media, error="probe_failed", exit=5)
        self.fake.unlink()
        self.call("inspect", self.media, error="probe_unavailable", exit=5)

    def test_probe_bounds(self):
        for out, err, excess in [(8 << 20, 64 << 10, False), ((8 << 20)+1, 0, True), (13, (64 << 10)+1, True)]:
            self.script(f"sys.stderr.buffer.write(b'x' * {err}); sys.stderr.flush()\n"
                        f"sys.stdout.buffer.write(b'{{\"streams\":[]}}'.ljust({out})); sys.stdout.flush()\n" +
                        ("time.sleep(60)" if excess else ""))
            self.call("inspect", self.media, **(dict(error="probe_limit", exit=5) if excess else {}))
            pid, _ = json.loads(self.log.read_text().splitlines()[-1])
            with self.assertRaises(ProcessLookupError):
                os.kill(pid, 0)

    def test_probe_timeout(self):
        self.script("time.sleep(60)")
        start = time.monotonic()
        self.call("inspect", self.media, error="probe_timeout", exit=5, timeout=38)
        self.assertGreaterEqual(time.monotonic() - start, 29)
        pid, _ = json.loads(self.log.read_text())
        with self.assertRaises(ProcessLookupError):
            os.kill(pid, 0)

    def inventory(self, path=None, **kw):
        return self.call("inspect", "--inventory-v1", "--", path or self.media, **kw)

    @unittest.skipUnless(sys.platform == "linux", "requires Linux procfs")
    def test_media_admission_and_invocation_bounds(self):
        self.call("inspect", "--inventory-v1", "--inventory-v1", self.media, error="usage", exit=2)
        self.call("plan", "--inventory-v1", self.media, error="usage", exit=2)
        mkv = self.bin / "mkvmerge"
        doc = b"\x42\x82\x88matroska"
        header = bytes.fromhex("1a45dfa3")
        for body in [header+b"\xff"+doc, header+b"\x9b"+doc,
                     header+b"\x96"+doc+doc, header+b"\x8d\xec\x8b"+doc,
                     header+bytes.fromhex("5010")+doc.ljust(4100), b"not-ebml"+doc]:
            self.media.write_bytes(body)
            self.inventory(error="media_type", exit=5)
        self.assertFalse(self.log.exists())
        self.media.write_bytes(header+b"\x8b"+doc)
        self.inventory(error="media_unavailable", exit=5)
        for script, error in [("print('X' * (8 << 20))", "media_limit"),
                              ("sys.stderr.write('X' * 65537)", "media_limit"),
                              ("sys.stderr.write('private')", "media_failed"),
                              ("sys.exit(1)", "media_failed")]:
            mkv.write_text(f"#!{sys.executable}\nimport os,sys\n"
                           "assert sys.argv[1:] == ['--output-charset','UTF-8','-J','/proc/self/fd/0']\n"
                           "assert 'FFREPORT' not in os.environ and 'LOG' not in os.environ\n" + script)
            mkv.chmod(0o700)
            self.inventory(error=error, exit=5)
        self.assertFalse(self.log.exists())  # second child never started

    @unittest.skipUnless(sys.platform == "linux", "requires Linux procfs")
    def test_media_blocked_observation_is_not_partial_policy(self):
        self.media.write_bytes(bytes.fromhex('1a45dfa38b428288') + b'matroska')
        mkv = dict(container=dict(type='Matroska', supported=True, recognized=True),
                   errors=[], warnings=['diagnostic'], tracks=[], attachments=[], chapters=[],
                   global_tags=[], track_tags=[])
        ff = dict(format=dict(format_name='matroska,webm'), streams=[], chapters=[])
        def output(tool, text):
            child = self.bin / tool
            child.write_text(f'#!{sys.executable}\nprint({text!r})')
            child.chmod(0o700)
        output('mkvmerge', json.dumps(mkv))
        output('ffprobe', json.dumps(ff))
        r = self.inventory()
        self.assertTrue(r['inventory']['blockers'])
        self.assertEqual(set(r), {'input','mode','inventory','languages'})
        output('mkvmerge', json.dumps(mkv | {'tracks': [{}] * 257}))
        output('ffprobe', json.dumps(ff | {'streams': [{}] * 256}))
        self.inventory(error='media_limit', exit=5)
        output('ffprobe', json.dumps(ff))
        output('mkvmerge', '{"tracks":[{"properties":{"track_name":"')  # truncated string, exit 0
        self.inventory(error='media_metadata', exit=5)
        output('mkvmerge', json.dumps(mkv))
        for raw in ['{', json.dumps(ff | {'packets': []}), '{"streams":[],"streams":[]}']:
            output('ffprobe', raw)
            self.inventory(error='media_metadata', exit=5)

    @unittest.skipUnless(sys.platform == "linux", "requires Linux procfs")
    def test_inventory_cancellation_reaps_probe(self):
        self.media.write_bytes(bytes.fromhex('1a45dfa38b428288') + b'matroska')
        tool = self.bin / 'mkvmerge'
        pid_file = self.root / 'child.pid'
        tool.write_text(f'#!{sys.executable}\nimport os,time\n'
                        f'with open({str(pid_file)!r}, "w") as f: print(os.getpid(), file=f)\n'
                        'time.sleep(10)\n')
        tool.chmod(0o700)
        with subprocess.Popen([BINARY, 'inspect', '--inventory-v1', '--', self.media],
                              cwd=self.root, env=self.env, stdout=subprocess.PIPE) as proc:
            try:
                deadline = time.monotonic() + 5
                while not pid_file.exists() and time.monotonic() < deadline:
                    time.sleep(0.01)
                self.assertTrue(pid_file.exists())
                proc.terminate()
                stdout, _ = proc.communicate(timeout=3)
                self.assertEqual(proc.returncode, 5)
                self.assertEqual(json.loads(stdout)['error']['code'], 'media_cancelled')
                self.assertFalse(Path('/proc', pid_file.read_text().strip()).exists())
            finally:
                if proc.poll() is None:
                    proc.kill()

    @unittest.skipUnless(sys.platform == "linux", "requires Linux procfs")
    def test_media_pinned_identity(self):
        header = bytes.fromhex('1a45dfa38b428288') + b'matroska'
        self.media.write_bytes(header)
        alias = self.root / 'alias.mkv'
        alias.symlink_to(self.media)
        replacement = self.root / 'replacement.mkv'
        replacement.write_bytes(header)
        # A controlled child swaps only the synthetic caller-visible name. Its input
        # FD remains on the original inode; accepting output from that FD is not enough.
        for child in ['mkvmerge', 'ffprobe']:
            alias.unlink()
            alias.symlink_to(self.media)
            (self.bin / 'mkvmerge').write_text(f'#!{sys.executable}\nprint("{{}}")')
            (self.bin / 'mkvmerge').chmod(0o700)
            target = self.bin / child
            target.write_text(f'#!{sys.executable}\nimport os,sys\n'
                              f'assert os.path.samefile(sys.argv[-1], {str(self.media)!r})\n'
                              f'os.unlink({str(alias)!r}); os.symlink({str(replacement)!r}, {str(alias)!r})\n'
                              'print("{}")')
            target.chmod(0o700)
            self.inventory(alias, error="source_changed", exit=5)
        target = self.bin / 'mkvmerge'
        time.sleep(0.01)  # distinguish ctime on coarse clocks
        target.write_text(f'#!{sys.executable}\nimport os\np={str(self.media)!r}\ns=os.stat(p)\n'
                          'with open(p,"r+b") as f: f.write(b"X")\n'
                          'os.utime(p, ns=(s.st_atime_ns,s.st_mtime_ns))\nprint("{}")')
        self.inventory(error="source_changed", exit=5)  # same inode, size and mtime

    @unittest.skipUnless(sys.platform == "linux", "requires Linux procfs")
    def test_real_media_observation(self):
        self.fake.unlink()
        for name in ['ffprobe', 'mkvmerge']:
            (self.bin / name).symlink_to(shutil.which(name))
        def generate(argv):
            subprocess.run(argv, cwd=self.root, stdin=subprocess.DEVNULL, check=True, timeout=12)
        generate(['ffmpeg','-nostdin','-v','error','-f','lavfi','-i','color=size=16x16:rate=1',
                  '-frames:v','1','-c:v','libvpx-vp9','-threads','1','-f','webm', 'disguised.mkv'])
        self.inventory('disguised.mkv', error='media_type', exit=5)
        self.assertEqual(self.call('inspect','disguised.mkv')['video']['codec'], 'vp9')
        generate(['ffmpeg','-nostdin','-v','error','-f','lavfi','-i','anullsrc=r=8000:cl=mono',
                  '-t','0.1','-threads','1','-c:a','flac','a.flac'])
        title = 'Español · 日本語'
        generate(['mkvmerge', '--command-line-charset', 'UTF-8', '-q', '-o', 'unicode.mkv',
                  '--track-name', '0:'+title, 'a.flac'])
        unicode_track, = self.inventory(self.root / 'unicode.mkv')['inventory']['tracks']
        self.assertEqual(json.loads(unicode_track['mkvmerge'])['properties']['track_name'], title)
        media = self.root / 'spanish.mkv'
        generate(['mkvmerge', '-q', '-o', media, '--language', '0:spa',
                  '--track-name', '0:Castellano', 'a.flac'])
        before = (media.read_bytes(), media.stat().st_ctime_ns, set(self.root.iterdir()))
        r = self.inventory(media)
        self.assertEqual(r, self.inventory(media))
        self.assertEqual((r['input'], r['mode']), (str(media), 'inventory_v1'))
        inv = r['inventory']
        self.assertEqual(inv['blockers'], [])
        self.assertEqual(inv['source'], r['languages']['source'])
        track, = inv['tracks']
        evidence = r['languages']['by_uid'][track['uid']]
        self.assertIsNone(evidence['region'])
        self.assertEqual(evidence['inferred_variant'], 'es-ES')
        self.assertEqual(evidence['state'], 'uncertain')
        self.assertIn('mkvmerge', evidence['title_sources'])
        self.assertEqual(before, (media.read_bytes(), media.stat().st_ctime_ns, set(self.root.iterdir())))

    def test_real_probe_is_read_only(self):
        self.fake.unlink()
        self.fake.symlink_to(shutil.which("ffprobe"))  # Nothing else (including ffmpeg) on CLI PATH.
        for name, codec in [("- clip.MKV", "ffv1"), ("clip.mp4", "mpeg4")]:
            media = self.root / name
            subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-f", "lavfi", "-i", "color=size=64x64:rate=1",
                            "-frames:v", "1", "-c:v", codec, "-threads", "1", media], check=True, timeout=10)
            before = (media.read_bytes(), media.stat().st_mtime_ns, set(self.root.iterdir()))
            self.assertEqual(self.call("inspect", "--", name)["video"]["codec"], codec)
            self.assertEqual(self.plan(media)["status"], "changes_required")
            self.assertEqual(before, (media.read_bytes(), media.stat().st_mtime_ns, set(self.root.iterdir())))
        audio = self.root / "audio.mkv"
        subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-f", "lavfi", "-i", "anullsrc",
                        "-frames:a", "1", "-c:a", "pcm_s16le", audio], check=True, timeout=10)
        self.assertIsNone(self.call("inspect", audio)["video"])
        self.assertEqual(self.plan(audio)["status"], "unsupported")
        self.media.write_text("ffconcat version 1.0\nfile 'clip.mp4'\n")
        self.call("inspect", self.media, error="probe_failed", exit=5)
        self.assertFalse((self.root / "report.log").exists())


if __name__ == "__main__":
    unittest.main(verbosity=2)
