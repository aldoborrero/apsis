# pyflows Transcode — Unmanic plugin

An [Unmanic](https://github.com/Unmanic/unmanic) plugin carrying the **pyflows**
transcode engine. The planning and ffmpeg-command logic is embedded in `_engine/`
(no pyflows install needed); Unmanic supplies the scanner, queue, worker and
post-processor.

By default (`normalization` absent or `mode: "off"`), per file it:
1. picks the pyflows **profile** by which configured library the file lives under,
2. runs `plan_file()` to skip already-compliant files (`on_library_management_file_test`),
3. emits pyflows' exact ffmpeg command, with **VAAPI → CPU fallback** (`on_worker_process`).

Non-video files (`.nfo/.jpg/.srt/...`) are ignored.

A file whose video is already in `skip_codecs` (e.g. HEVC) is still processed when
its audio or subtitles do not match the profile: the video is stream-copied and
only the audio/subtitle tracks are normalised. With an mkv output the source's
attachments (ASS fonts) are copied along.

## Install

1. Copy this directory into Unmanic's plugins dir as `pyflows_transcode`:
   ```
   <unmanic-config>/plugins/pyflows_transcode/
   ```
2. Make the engine's deps (`pydantic>=2`, `pyyaml`) importable. Debian's system
   Python blocks `pip` (PEP 668) and ships pydantic v1, so vendor them next to the
   plugin: `pip install --target plugins/pyflows_transcode/site-packages pydantic pyyaml`
   (the plugin adds a sibling `site-packages/` to `sys.path` if present).
3. Provide a pyflows `config.yaml`. By default the plugin reads
   `config.yaml` next to `plugin.py`; override with the env var
   `PYFLOWS_UNMANIC_CONFIG=/path/to/config.yaml`. Start from
   [`config.example.yaml`](config.example.yaml).
   **The library `path`s must match what Unmanic sees on disk.**
4. Register the plugin and add it to each library's flow under both
   **Library File Tests** and **Worker** stages (or insert
   `library_management.file_test` + `worker.process` rows into
   `librarypluginflow`).

Optional env: `PYFLOWS_FFMPEG`, `PYFLOWS_FFPROBE` (default: jellyfin-ffmpeg).

## Shadow: independent read-only sweep, legacy processing stays active

**`shadow` behaves like `"off"` in both Unmanic hooks.** Legacy filtering,
queue decisions, encoding, cache output and possible original replacement all
continue. It is not a safety switch for media. No shadow thread, probe, model,
queue, extra worker or automatic scan runs inside Unmanic. `dry_run` is the
separate mode below that suppresses legacy processing for a profile. `apply`
remains invalid. A nested `dry_run` library still takes precedence.

### Configuration

Merge these keys into the existing profiles in `config.yaml`. Do not replace
library mappings or the required legacy settings. The YAML anchor is optional:
remove `ugiat` from **all** blocks if not using authenticated evidence. This
example reads only previously [prewarmed summaries](#optional-ugiat-evidence-in-preview).

```yaml
profiles:
  movie:
    normalization:
      mode: shadow
      content_class: movie
      policy_version: v1
      ugiat: &evidence {cache_dir: /private/ugiat-cache, key_file: /private/keys/ugiat, window_seconds: 180}
  tv:
    normalization: {mode: shadow, content_class: tv, policy_version: v1, ugiat: *evidence}
  anime:
    normalization: {mode: shadow, content_class: anime, policy_version: v1, ugiat: *evidence}
  kids:
    normalization: {mode: shadow, content_class: by_subdir, policy_version: v1, ugiat: *evidence}
  documentary:
    normalization: {mode: shadow, content_class: by_subdir, policy_version: v1, ugiat: *evidence}
```

Use canonical absolute library paths. The longest matching directory wins.
`by_subdir` is shadow-only: `movies/` means movie, `shows/` means TV, directly
below each root, case-sensitive. Other paths in these mixed libraries are
skipped, including loose files. Only regular `.mkv` files in shadow libraries
whose `extensions` include MKV are analyzed. Hidden entries, symlinks, sidecars
and nested libraries assigned to other modes are excluded. The companion reads
a fresh config each run; restart scanner and workers after changing their own
cached mode, especially when coming from `dry_run`.

### Optional observer: Rust Media v1

No executable is discovered automatically. To select Rust **for one profile**,
add `apsis_cli` to its existing normalization block, for example:

```yaml
normalization:
  mode: dry_run
  policy_version: v1
  content_class: movie
  apsis_cli: /absolute/trusted/package/bin/apsis
```

Both dry-run hooks call only `apsis inspect --media-v1 movie -- FILE` and log
aggregate counts, not the filename or track labels. The worker must still see
the original regular file, not a different cache copy. A CLI, source or config
failure consumes the hook without invoking the Python preview, planner, queue
or encoder. The plugin does not revoke previous plugins' queue flags. With
`mode: shadow` the **external scanner alone** uses the selected observer;
both hooks still do legacy processing. `by_subdir` works in the scanner as
above. Omit `apsis_cli` to retain the Python reference. An explicit null or
empty value is invalid, not a request to fall back. The option is invalid
with `off` or `ugiat`; Python evidence, keys, predictions and deep/track
comparisons are not part of Rust Media v1. `--compare-policy`/`--show-tracks`
are Python-only. No YAML-to-TOML translation, `apsis plan` or extra Python
probe is involved. The only Rust policy input is `movie`, `tv` or `anime`.

Use a trusted, immutable package with pinned probes (the tested build bundles
mkvmerge 104). On Linux with procfs and pidfds, the caller pins/checks the
original identity and admits only the expected CLI v1 envelope, Media v1
sources, library, UID coverage and advice states. The CLI has a minimal
environment (`LC_ALL=C`, system `PATH`; a packaged wrapper can prefix its own
probes). Its outer budget is 65 s, 8 MiB stdout and 64 KiB stderr; even a
successful response with diagnostics is rejected. The supervisor runs outside
the host's process group. If the host dies, control-pipe EOF triggers cleanup
of the CLI group and adopted probes, including those in separate sessions.
This assumes trusted tools; it is not a sandbox or proof about payloads.
A clean v1 `inspect` error `media_type` with exit 5 and stable source is cached
as `rust_out_of_scope` (e.g. WebM named `.mkv`). One `media_failed` response
is cacheable as `rust_blocked`: exit 5, no result, `error.probe_blocker` exactly
`mp3_header_missing` and the complete matching `error.source`. It is **not** a
successful probe or a partial inventory. An ordinary valid exit-0 blocked
inventory may additionally report `result.probe_blocker: unknown_stream_codec`.
It retains its other blockers. Both reasons count once per file; neither is
inferred from stderr, names or streams in Python. Other errors are retried on the
next sweep, not inside the call. Shadow fingerprints include config/backend, adapter code
and the selected executable's stat identity. The scanner fingerprints its
configured `--ffprobe` and `mkvmerge` from its own PATH; those need not be the
programs the Rust CLI actually launched. The adapter starts the CLI with
`os.defpath`, **not** the scanner PATH or configured ffprobe. Use an immutable
wrapper that pins the Rust executable and both probes (and their runtime
closure); select a new wrapper/package path whenever any dependency changes.
The fingerprint does not follow a wrapper to hash its targets. After changing
anything behind an unchanged launcher or system PATH, use `--refresh` or fresh
state before interpreting counts, including cached blockers.

**Compare on the same small synthetic fixture set, with two fresh state
directories.** Use two otherwise matching `mode: shadow` configs pointing at
the same fixture directories: `python.yaml` without `apsis_cli` and `rust.yaml`
with it. Disable Ugiat in both. From the integration directory, for example:

```sh
umask 077
mkdir -m 700 /private/fixture-python-state /private/fixture-rust-state
python3 -B shadow_scan.py run --config /private/python.yaml --state-dir /private/fixture-python-state --limit 5
python3 -B shadow_scan.py run --config /private/rust.yaml --state-dir /private/fixture-rust-state --limit 5
```

Check `seen`, `attempted`, `skipped`, errors and library coverage first. `last_known`
includes cached observations; it isn't a count of this run's attempts. Python
normalization classes (e.g. `noop`, `existing_encode`) count **files under the
Python profile**. Rust `rust_blocked` and `rust_advisory` count **observations
of files**. `rust_advice_tracks` counts **track UIDs** by advice, including
`keep` with or without suggested metadata edits. None is equivalent to a
Python plan, proof of preservation, authorization to remove a track, or an
instruction to enqueue. Do not sum or subtract these different populations.

The adapter projects the typed [Media v1](../../docs/media-v1.md) result without
reading another file or parsing the opaque probe JSON. Optional `suggestions`
and `coverage` are not required from an older CLI. In `last_known`, per library:

| Series | Unit and interpretation |
|---|---|
| `rust_action_tracks` / `_files` | Track UIDs / files with each `audio:` or `subtitle:` action or difference (`rename`, `retag`). Count `suggestions` if present, otherwise the historical `keep` fields. `review` can have a metadata suggestion. ISO and IETF together still count as **one** retag per UID. |
| `rust_reason_*`, `rust_language_reason_*`, `rust_role_*` | Tracks / files per type and distinct policy reason, language reason or reported role. Roles from titles and flags remain separate; e.g. `subtitle:title_roles:sdh`. Unknown reason text becomes `other`. |
| `rust_mapping_rows` / `_files`, `rust_blocker_rows` / `_files` | MKV track rows by type and reported mapping status (even when UID is unusable); final policy blocker rows by code, not unique tracks. Only count propagated blockers once, not again in inventory and languages. |
| `rust_probe_blocker_files` | Files with a confirmed probe blocker. Generic probe errors are not counts of this kind. |
| `rust_coverage_tracks` / `_files` | UIDs / files per reported category, including unresolved audio and subtitles. Files additionally count one state per exact `es-ES`/`es-419` and class, or the coverage blocker. Only positive observations are pooled under `es_other_declared` for other declared countries/regions. `not_observed` is **not** proof that a dub or matching subtitle is missing. No coverage series from an older CLI means **not reported**. |
| `rust_outside_profile_subtitle_review_tracks` / `_files` | Subtitle UIDs / files for each reported `language_only` or `protected` observation. Both are already counted as `review`; do not add them to action totals. `language_only` does not mean ordinary or removable. An absent series means **not reported**, including for older CLIs. |
| `rust_review_groups`, `rust_group_member_tracks` / `_files` | Group count / member UIDs / files by `audio` or `full_subtitle`. Alternatives for review, not pairs, duplicate counts or removal candidates. |

A file contributes at most one to each `_files` key even if several tracks have
the same signal. Keys can overlap. No UID, variant from free text, suggested
value, title, blocker field path or raw probe diagnostic is persisted in these
series. Cache invalidation and `--refresh` apply to blocked observations too.

`errors.media_limit` and `errors.media_timeout` mean a metadata tool exceeded
its output budget or deadline inside the CLI. `cli_limit` and `cli_timeout`
refer instead to the adapter's own budgets. These are errors, not partial or
blocked observations: they remain visible in `last_known` but the next run
attempts the file again, even without `--refresh`.

### Run and monitor on Linux

Use Python 3.12 with Pydantic v2 and PyYAML (the plugin's adjacent
`site-packages/` is supported), `/proc/self/fd`, `mkvmerge` on `PATH` and a
trusted `ffprobe`. Run from the plugin directory as a restricted service UID.
The state directory must already exist, be local, dedicated, outside every
library, owner-only 0700, with no symlink or untrusted writable ancestor.
Use a separate directory from Ugiat. No running Unmanic or API is required.

```sh
umask 077
mkdir -m 700 /private/shadow-state
# Pilot: up to ten actual analyses; unchanged hits do not consume the limit.
python3.12 -B shadow_scan.py run --config /private/config.yaml --state-dir /private/shadow-state --ffprobe /usr/bin/ffprobe --limit 10
# Full sweep / resume / periodic command. No Unmanic queue or rescan trigger.
python3.12 -B shadow_scan.py run --config /private/config.yaml --state-dir /private/shadow-state --ffprobe /usr/bin/ffprobe
# Run from a separate terminal, including during a sweep:
python3.12 -B shadow_scan.py status --state-dir /private/shadow-state
python3.12 -B shadow_scan.py status --state-dir /private/shadow-state | jq '.progress, .last_known'

# Optional offline fallback only after the authenticated fast pass and shadow scan.
# Mount the model, fast cache, private key, state and media read-only; deep-dir is 0700.
python3.12 -B shadow_deep.py run --config /private/config.yaml --state-dir /private/shadow-state --deep-dir /private/deep --model /private/variety.bin --limit 3
# Remove --limit to resume. deep_* are review hints only, never automatic classifications.
python3.12 -B shadow_deep.py status --config /private/config.yaml --state-dir /private/shadow-state --deep-dir /private/deep
```

`--config` defaults to `PYFLOWS_UNMANIC_CONFIG` or adjacent `config.yaml`;
`--ffprobe` defaults to `PYFLOWS_FFPROBE` or Jellyfin's binary. `--refresh`
forces reanalysis. The JSON summary shows `writer_active`, last checkpoint
(`seen`, `attempted`, `skipped`, `errors`, `walk_errors`, Unix timestamps)
and `last_known` counters by configured library name. Classifications count
files; reason, warning and blocker codes count occurrences. Ugiat counts mix
file-level statuses, track-level decisions and title comparisons. They are
review signals, not instructions. `running` without a writer indicates a
stale checkpoint after interruption. Rerun the full command, not `--refresh`.
Exit 0 means complete or limited; 1 means per-file or traversal errors;
2 means setup, lock, storage or other fatal failure. No raw exceptions or
media paths are printed. Inspect `progress.state`, not just the exit code.

The SQLite database keeps the latest result per hashed absolute path, not
inventories, filenames, dialogues, cache filenames, key material or history.
`last_known` **includes old paths** after removal, renames or scope changes;
use a new empty directory for a fresh census. Each attempt commits separately.
Errors retry on the next sweep. Unchanged successful inputs skip both probes
when file identity, effective config, analyzer code, tool identities and
relevant evidence metadata match. Evidence metadata is indexed once per sweep
(up to 65,536 entries per configured cache); changes during a run may wait for
the next sweep. This is not content hashing or a filesystem snapshot. Keep
reports private: path hashes can be guessed. The database is capped at 128 MiB;
allow space for SQLite's transient rollback journal as well. If full, stop the
timer and archive the closed state directory before starting a new one.

For scheduling, use an external `Type=oneshot` service and `OnUnitInactiveSec=`
timer, `Nice=15`, `IOSchedulingClass=idle`, `UMask=0077`, `ProtectSystem=strict`,
read-only media, code, config and evidence mounts, and only the report directory
writable. Keep `/proc/self/fd` available. Do not grant GPU, model, network or
Unmanic API access. Allow enough time for a full serial sweep; the directory
lock refuses a second writer. Stop the timer to stop analysis. Removing only
`shadow` settings restores the same legacy behavior, not deleted tracks.

## Preview MKV normalization (experimental, read-only)

**`dry_run` suspends this plugin's entire legacy flow for the selected profile.**
It is not a simulation of the legacy ffmpeg command. Start with an isolated
synthetic library, not a production queue. Use this checkout: older plugin
versions can silently ignore unknown settings and continue transcoding.

1. Make `mkvmerge` available on `PATH` and set `PYFLOWS_FFPROBE` to a working
   ffprobe in **both** scanner and worker environments. The YAML binary paths
   don't select the tools. Preview needs neither `mkvpropedit` nor an encoder.
2. Add this block alongside `video`, `audio`, `subtitles` and `output` in the
   chosen profile, not at the top level. Use `movie`, `tv` or `anime` and MKV
   output. Leave documentary unconfigured. Every library sharing the profile
   is affected; the longest matching library path wins.

   ```yaml
   normalization:
     mode: dry_run
     content_class: movie
     policy_version: v1
   ```

3. Restart scanner and workers after changes (configuration is cached per
   process). Scan a synthetic MKV. Check INFO logs for `MKV preview:` JSON,
   the expected `profile`, `stage`, `policy` and matching `config_digest` if a
   worker also runs. Treat logs as sensitive: they include paths and titles.
   No worker is scheduled by preview. A missing report is not proof of safety:
   check the installed code, config nesting, mounts and log level.
4. Inspect `classification`, `reasons`, `warnings`, `blockers` and `unverified`.
   `noop` means no proposed work. `metadata`, `remux` and `existing_encode`
   describe proposals only. `blocked` includes failed probes and ambiguous
   stream identities. Other video containers are `out_of_scope`; non-video
   sidecars are ignored. None of these results falls back to legacy processing.
   The worker returns an empty command even for already queued jobs. This does
   **not** cancel another plugin's queue flag, stop other plugins or undo a
   running command.

Preview preserves audio, subtitle tracks and flags. It proposes subtitle order,
not extraction or deletion. Japanese movie/TV subtitles remain for review;
regional pairs are not proof of equivalent cues. No trusted title provider is
connected. Neither hook writes media, cache candidates or report files in
preview. `apply` is rejected. The Linux cache runner is for tiny synthetic tests
only; it does not establish host replacement safety, index integrity, or general
HDR/Dolby Vision/CC preservation. See [the audit](MKV_NORMALIZATION.md).

### Reading the review evidence

- `tracks[].evidence.language` compares ISO 639-2/B and /T aliases with the
  IETF primary language. Source codes stay in `before` and `after`. Only the
  exact tags `es-ES` and `es-419` supply `region_tag` (lowercase in the
  report); they describe metadata, not verified speech. `region_hints` are
  Spanish-context title clues, never regional assignments. A contradiction
  can veto a proposed pairing. `und` does not become Spanish from a title.
- `role_review:<uid>` points to `role_differences`, e.g. `forced:title_only`
  or `sdh:flag_only`. A missing title label isn't evidence that a flag is
  wrong. Signs and songs have no dedicated Matroska bit and do not imply
  forced. No flags are rewritten.
- `duplicate_review.pairs` lists same-base-language internal subtitle pairs
  for inspection, not confirmed duplicates. Check `uids`, `format`,
  `role_signals` and `region` against the individual tracks. `unknown` is
  missing evidence, not a match. At most 100 pairs are listed (`truncated`
  indicates more). The action is always `keep_both`, even for identical cues.
  The hooks never extract or read dialogue. Edition, text, timing and lexical
  comparisons require separate [offline samples](MKV_NORMALIZATION.md#offline-review-experiment).
- Preview subprocesses use `C.UTF-8` locally to avoid truncating accented
  metadata. Ensure this locale is available; probe errors still block work.

To restore **legacy processing**, remove the block or replace it with
`normalization: {mode: "off"}` and restart all processes. Quote `"off"` because
PyYAML otherwise reads a boolean. This can resume track filtering and original
replacement; it does not recover previously removed tracks. To stop processing,
disable the plugin in both stages instead.

### Optional Ugiat evidence in preview

Disabled by default. **Do not install a model in the scanner.** Only a separate,
authorized [offline batch](MKV_NORMALIZATION.md#blind-offline-ugiat-comparison)
reads sampled dialogue. The hooks read small, authenticated local summaries
for the actual input (`file_in` on a worker), after planning has finished.

1. On Linux, use the same service UID, source filesystem and trusted probe
   versions for prewarming and preview. Use private, local directories outside
   the media tree. Create the key once, not on each batch. For example, with
   `/private` already owned by that UID and mode 0700:

   ```sh
   umask 077
   mkdir -m 700 /private/ugiat-cache /private/keys
   python3.12 -c 'import secrets; open("/private/keys/ugiat", "xb").write(secrets.token_bytes(32))'
   chmod 400 /private/keys/ugiat
   python3.12 -B evaluate_ugiat.py --sample /private/sample.jsonl --model /private/variety.bin --cache-dir /private/ugiat-cache --cache-key-file /private/keys/ugiat --window-seconds 180 > /private/results.jsonl
   ```

   This mode additionally requires `mkvmerge` and `_engine/inventory.py`.
   Existing unsigned `blind-v2` results **cannot** be imported or signed
   retrospectively; prewarm again. Inspect `status` for each requested index.
   Existing authenticated `uid-hmac-v1` entries remain valid for unchanged
   bindings. Use ffprobe subtitle indices counting *all* subtitles, not just
   eligible tracks.
2. Mount only the cache and key directories read-only for scanner and workers.
   Use absolute paths without symlinks. Directories must be private (0700 or
   0500), files 0400 or 0600, owned by that UID or root and readable by the
   service. The key is 32 raw random bytes, not hex or a YAML secret. Anyone
   with the key can forge results, so trust both processes. Keep the model,
   sample, logs and batch results outside these mounts.
3. Under the selected profile, use the following **instead of** the inline
   normalization example. Restart both processes after config changes.

   ```yaml
   normalization:
     mode: dry_run
     content_class: movie
     policy_version: v1
     ugiat:
       cache_dir: /private/ugiat-cache
       key_file: /private/keys/ugiat
       window_seconds: 180
   ```

`MKV preview:` now includes a separate `ugiat` section. `tracks` provides UID,
subtitle-relative index, window scores, prediction or abstention, and any
contradictions with titles, tags or lexical hints. `pairs` can show the two
median `es_ES` scores in UID-list order, their absolute gap and higher UID for
review only. That strict ranking still requires opposite explicit regional tags,
matching full-track roles and three agreeing windows per track.

A `blocked` plan can still have read-only evidence. `mapping_scope: subtitle_only`
means only unrelated groups (e.g. two indistinguishable audio tracks) remained
ambiguous. Every analyzed subtitle still has an exclusive UID and ffprobe
match. `inventory_blockers` remains visible in both the signed prewarm output
and the Ugiat appendix. No such result permits remuxing or writing media.

`title_comparisons` is a separate descriptive check: do the two median
`es_ES` scores follow **opposite title hints**? It requires six scored windows
but not individual consensus. `delta_es_ES` is the Spain-hinted median minus
the Latin-America-hinted median. `concordance` is `agree`, `disagree` or `tie`
(no `higher_uid` winner on ties). `individual_vs_title` preserves abstentions
and disagreements in UID order. Even agreement cannot verify coverage, identify
a translation or turn an abstention into a label.

A second track is **not** evidence of a second region. No result
changes a label, flag, order, removal decision or queue state. Missing, stale,
unsafe or invalid evidence produces a reason, never an online retry. Remove
only `ugiat` to stop these reads while keeping `dry_run` active.

## Operational notes (legacy flow)

- **Replace-original** is handled by Unmanic's post-processor (output container
  is mkv); the plugin writes to `file_out` and lets Unmanic move it back.
- **Cache:** point Unmanic's `cache_path` at the same disk as the media — a full
  HEVC temp is several GB and will fill a small root disk.
- **Shared GPU:** keep the worker count low (1–2). Unmanic ties concurrency to
  worker count, so that throttles concurrent VAAPI encodes.
- **Audio safety:** commentary is removed before filtering by language, and the main
  track (flagged original, else default, else first) and untagged tracks are always
  kept, whatever `keep_languages` says. If no track matches, all are kept. A plan that
  would still drop all audio is refused, since Unmanic replaces the original.

## Tests

```
pytest integrations/unmanic/tests
```

Use pytest, Pydantic v2 and PyYAML. For full CPU coverage put `ffmpeg` (with
libx264), `ffprobe`, `mkvmerge` and `mkvpropedit` on `PATH` and run with `-rs`;
check that **no tests skipped**. Fixtures use temporary files and a host double,
not Unmanic or a media library.

## Not handled here

Sonarr/Radarr **rescan + rename** after transcode (so the *arr filenames /
mediainfo match the new codec) is a separate concern — wire it as an Unmanic
post-processor or via the *arr APIs. See the project docs.
