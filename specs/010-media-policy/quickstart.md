# Validate locally

In the Linux Nix development shell with Rust, ffmpeg and mkvtoolnix, from the repository root:

```sh
export CARGO_BUILD_JOBS=4 RUST_TEST_THREADS=4
cargo run --locked -p apsis-cli -- policy --config specs/010-media-policy/reference.toml --library anime
cargo test --locked -p apsis-engine -p apsis-cli --test policy
```

Expect Japanese first and no probe. Substitute `tv` for inherited Spanish first, or `absent` for failure. Tests generate private synthetic observations and exercise the [contract](contracts/advice.md), including repeated decisions, mixed drift and rejected selections. Do not supply library files.
