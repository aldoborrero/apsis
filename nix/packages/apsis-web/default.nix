{ inputs, pkgs, ... }@args:
let
  r = import ../../rust.nix args;
  build = r.common // {
    pname = "apsis-web";
  };
  # cargo-leptos 0.3 builds the server in target/ and the client in
  # target/front/. Match both release invocations without running bindgen,
  # the CSS pipeline or wasm-opt on Crane's dummy workspace.
  cargoArtifacts = r.crane.buildDepsOnly (
    build
    // {
      doCheck = false;
      buildPhaseCargoCommand = ''
        cargo build --locked --release -p apsis-web --bin apsis-web --no-default-features --features ssr
        cargo build --locked --release -p apsis-web --lib --no-default-features --features hydrate \
          --target wasm32-unknown-unknown --target-dir target/front
      '';
    }
  );
in
r.crane.mkCargoDerivation (
  build
  //
    r.packageSource
      [ ../../../crates/engine ../../../crates/common ../../../crates/web ]
      [
        ../../../crates/web/style
        (pkgs.lib.fileset.maybeMissing ../../../crates/web/public)
      ]
  // {
    inherit cargoArtifacts;
    # Keep buildPackage's reference cleanup without its Cargo JSON installer:
    # cargo-leptos produces two outputs, and panic paths can retain all vendors.
    disallowedReferences = [
      r.common.cargoVendorDir
      r.toolchain
    ];
    nativeBuildInputs = r.webTools ++ [
      r.crane.removeReferencesToVendoredSourcesHook
      r.crane.removeReferencesToRustToolchainHook
    ];
    # Separate invocations keep two nested Cargo processes from each taking NIX_BUILD_CORES.
    buildPhaseCargoCommand = ''
      cargo leptos build --release --cargo-frozen --frontend-only
      cargo leptos build --release --cargo-frozen --server-only
    '';
    installPhaseCommand = ''
      install -Dm755 target/release/apsis-web "$out/bin/apsis-web"
      pkg=target/site/pkg/apsis-web
      test -s "$pkg.css"
      grep -qw hydrate "$pkg.js"
      test "$(od -An -tx1 -N4 "$pkg.wasm" | tr -d ' ')" = 0061736d
      mkdir -p "$out/share/apsis-web"
      cp -R target/site "$out/share/apsis-web/site"
    '';
    meta = {
      description = "Apsis Leptos operator console and browser assets";
      mainProgram = "apsis-web";
      platforms = pkgs.lib.platforms.linux;
    };
  }
)
