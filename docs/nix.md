# Building Apsis with Nix

`flake.lock` pins `nixos-unstable`, Blueprint, Fenix, Crane and treefmt-nix. The two supported hosts are `x86_64-linux` and `aarch64-linux`; build on the corresponding host. The default development shell, Cargo builds and Rust checks use the same Fenix **stable** compiler, native and `wasm32-unknown-unknown` std, Clippy and rustfmt. This selects build tooling, not a new Cargo MSRV. `nix develop -c rustc -Vv` and `nix develop -c cargo -Vv` report the versions. The shell also supplies matching standard library sources for Rust Analyzer, Python tooling and local orchestration tools. Entering it does not start any services. The selected components do not include the optional `llvm-tools` or `rust-docs` (local HTML manuals). The previous package builds were exercised on x86_64 Linux; AArch64 was evaluated, not built or run.

```sh
nix flake check --no-build --all-systems
nix build --dry-run .#apsis .#apsis-cli .#apsis-web
nix build .#apsis       # bin/apsis-coordinator and bin/apsis-worker
nix build .#apsis-cli   # bin/apsis; no daemon, NATS or host media tools required
nix build .#apsis-web   # bin/apsis-web and share/apsis-web/site/{pkg,...}
```

The CLI keeps its Cargo/Python contract tests. Its install check uses the installed wrapper with an empty `PATH` to inspect a temporary generated Matroska file with packaged `ffprobe` (basic mode) and `mkvmerge` plus `ffprobe` (`--inventory-v1`). The web package runs cargo-leptos, not a server-only Cargo build: it installs the SSR executable and checks CSS, JS hydration glue and the WASM magic bytes before copying the site. `wasm-bindgen-cli` is selected by the **exact** `wasm-bindgen` version in `Cargo.lock`, not nixpkgs' rolling CLI alias. A lock update without a matching packaged CLI should fail evaluation; don't change the crate or install an unpinned CLI to skirt that error.

## Checks without services

```sh
system=x86_64-linux  # or aarch64-linux
nix build ".#checks.$system.rustfmt"        # cargo fmt --all -- --check
nix build ".#checks.$system.clippy"         # native/default features, all targets, -D warnings
nix build ".#checks.$system.engine-tests"   # engine + probe-exec, including CPU media fixtures
nix build ".#checks.$system.pkgs-apsis-cli" # the package itself, not a duplicate test run
```

`nix fmt` remains the treefmt Nix/Python formatter. Blueprint also registers packages and development shells as checks, so `nix flake check` without `--no-build` is a broader build than these individual commands. Clippy analyzes test targets but does not execute them. The tests above do not run the daemon/web service suites, start NATS, run `crash_safety`, or need GPU access. Cargo's built-in runner covers the selected suites (including doctests); nextest would add a tool without adding a distinct check here.

## What gets reused

- nixpkgs imports the original Cargo lock once as a vendor directory. Crane consumes it offline; nixpkgs' own Rust compiler is **not** the Apsis toolchain.
- `buildDepsOnly` builds dummy workspace targets. Each package consumes its own compatible cache; the two daemons share one release build. Do not mix the CLI, daemon, native Clippy `dev`, or engine `probe-exec` feature graphs just because they share a lock. Cargo can still rebuild dependencies when compilation modes or flags differ.
- The web dependency build mirrors cargo-leptos' two release invocations: the native `ssr` binary under `target/`, and the `hydrate` library alone under `target/front/` for `wasm32-unknown-unknown`, both with default features off. Only the real build processes CSS, generates bindgen glue and optimizes the WASM. Revisit these arguments/paths if upgrading cargo-leptos or changing `[package.metadata.leptos]`.
- Reuse does not mean every dependency is fresh: in the x86_64 web build, Cargo compiled `leptos_config` 0.8.10 in the dependency stage **and again** in the real frontend and server stages. cargo-leptos sets build-time environment as well as target, features and profile. A stable derivation path proves input isolation for that change, not byte-identical binaries from independent rebuilds.
- Cargo resolves all listed workspace members even for `-p`. Each final package keeps all manifests, the real Rust files of its selected members (including their tests), and the required non-Rust assets. For excluded members only, Nix passes relative `.rs` names, **not their contents**, to the unpacked build. A marker at each such path allows Cargo to discover the same targets; trying to compile a marker is a hard error. When adding a workspace dependency to a package, add its member to `packageSource`. Rustfmt, Clippy and the engine check use real sources, not markers.
- Editing an excluded member's Rust contents does not change the package derivation. Adding/removing a `.rs` path in that member, editing an active member's tests, or changing manifests can still invalidate it. Docs and Python integrations aren't package inputs; changing web CSS affects the web output, not the native packages or the dependency cache.
