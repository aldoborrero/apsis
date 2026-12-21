"""Prepare private sources for ONE offline Linux CLI test harness, never a package."""

import os
from pathlib import Path
import shutil
import sys
import tempfile

if sys.argv[1:] != ["--private-cli-test-256"]:
    raise SystemExit("explicit private CLI test snapshot required")
os.umask(0o077)
root = Path(__file__).resolve().parents[2]
out = Path(tempfile.mkdtemp(prefix="copy63-private-"))
for name in ("Cargo.toml", "Cargo.lock", "rustfmt.toml"):
    shutil.copyfile(root / name, out / name)
for member in ("cli", "engine", "common", "coordinator", "worker", "web"):
    dest = out / "crates" / member
    src = root / "crates" / member
    dest.mkdir(parents=True)
    shutil.copyfile(src / "Cargo.toml", dest / "Cargo.toml")
    if member in {"cli", "engine"}:
        shutil.copytree(src / "src", dest / "src")
    else:
        # Manifest and target discovery for --locked, no service implementations.
        (dest / "src").mkdir()
        for entry in ("main.rs", "lib.rs"):
            if (src / "src" / entry).is_file():
                (dest / "src" / entry).write_text('compile_error!("private CLI test only");\n')


def replace_once(file, old, new):
    path = out / file
    text = path.read_text()
    if text.count(old) != 1:
        raise SystemExit("snapshot input has changed; review required")
    path.write_text(text.replace(old, new))


replace_once("crates/engine/src/media/execution.rs", "MAX_TRIAL_BYTES: u64 = 16 << 20;",
             "MAX_TRIAL_BYTES: u64 = 256 << 20;")
replace_once("crates/cli/src/main.rs", "mod input;",
             '#[cfg(not(all(test, target_os = "linux", target_arch = "x86_64")))]\n'
             'compile_error!("private Linux x86_64 CLI test only");\nmod input;')
replace_once("crates/cli/src/copy_trial.rs", "mod tests;", 'mod tests;\n#[path = "manual.rs"]\nmod manual;')
shutil.copyfile(Path(__file__).with_name("manual.rs"), out / "crates/cli/src/manual.rs")
# Pin the two observation executables in this private test harness; preserve all
# argv, UTF-8 handling, capture limits, parser, FD and identity checks verbatim.
replace_once("crates/cli/src/media.rs", "let mut cmd = Command::new(tool);", '''let mut cmd = Command::new(match tool {
        "mkvmerge" => concat!(env!("APSIS_TEST_MKVTOOLNIX_BIN"), "/mkvmerge"),
        "ffprobe" => concat!(env!("APSIS_TEST_FFMPEG_BIN"), "/ffprobe"),
        _ => return Err(Error::Input),
    });''')
print(out)
