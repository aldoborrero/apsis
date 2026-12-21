# Shared by Blueprint packages, checks and the default dev shell.
{ inputs, pkgs, ... }:
let
  inherit (pkgs) lib;
  root = ../.;
  system = pkgs.stdenv.hostPlatform.system;
  fenix = inputs.fenix.packages.${system};
  toolchain = fenix.combine [
    (fenix.stable.withComponents [
      "cargo"
      "rustc"
      "rust-std"
      "clippy"
      "rustfmt"
      "rust-analyzer"
    ])
    fenix.targets.wasm32-unknown-unknown.stable.rust-std
  ];
  crane = (inputs.crane.mkLib pkgs).overrideToolchain toolchain;
  fs = lib.fileset;
  members =
    map (name: root + "/${name}")
      (builtins.fromTOML (builtins.readFile ../Cargo.toml)).workspace.members;
  rustFiles = fs.fileFilter (f: f.hasExt "rs");
  source =
    dirs: extras:
    fs.toSource {
      inherit root;
      fileset = fs.unions (
        [
          ../Cargo.toml
          ../Cargo.lock
        ]
        ++ map (dir: dir + "/Cargo.toml") members
        ++ map rustFiles dirs
        ++ extras
      );
    };
  # Cargo discovers targets of every workspace member, including those outside
  # the selected dependency graph. Preserve their file *names*, not contents.
  packageSource =
    active: extras:
    let
      excluded = lib.subtractLists active members;
      paths = map (lib.path.removePrefix root) (fs.toList (fs.unions (map rustFiles excluded)));
    in
    {
      src = source active extras;
      postPatch = ''
        for path in ${lib.escapeShellArgs paths}; do
          test ! -e "$path"
          mkdir -p "$(dirname "$path")"
          printf '%s\n' 'compile_error!("unexpected dependency on excluded Nix workspace member");' > "$path"
        done
      '';
    };
  # The policy contract tests embed this example at compile time.
  policyExample = ../examples/unmanic/apsis.toml;
  allRust = source [ ../crates ] [ policyExample ];
  common = {
    # Checks always see real Rust; Crane builds its dependency skeleton from
    # the full workspace. Only the final -p builds apply packageSource.
    src = allRust;
    strictDeps = true;
    version = "0.0.0";
    # The cache is an intermediate output, never part of a package or CI result.
    doInstallCargoArtifacts = false;
    # Keep nixpkgs' lockfile importer: Crane accepts its Cargo vendor layout.
    # This avoids a second fetch/unpack graph and does not select nixpkgs rustc.
    cargoVendorDir = pkgs.rustPlatform.importCargoLock { lockFile = ../Cargo.lock; };
  };
  # Match each consumer's package/target selection rather than unifying
  # release, test and wasm graphs in a single --workspace build.
  releaseDeps =
    args:
    crane.buildDepsOnly (
      args
      // {
        doCheck = false;
        buildPhaseCargoCommand = "cargoWithProfile build ${args.cargoExtraArgs}";
      }
    );
  lock = builtins.fromTOML (builtins.readFile ../Cargo.lock);
  bindgenVersion =
    (lib.findSingle (
      p: p.name == "wasm-bindgen"
    ) (throw "Missing wasm-bindgen") (throw "Multiple wasm-bindgen versions") lock.package).version;
  webTools = [
    pkgs.cargo-leptos
    pkgs.binaryen
    pkgs."wasm-bindgen-cli_${lib.replaceStrings [ "." ] [ "_" ] bindgenVersion}"
  ];
in
{
  inherit
    toolchain
    crane
    source
    packageSource
    policyExample
    common
    releaseDeps
    webTools
    ;
  # Editors can navigate the standard library without adding sources to every build.
  rustSrc = fenix.stable.rust-src;
  mediaTools = [
    pkgs.ffmpeg-headless
    pkgs.mkvtoolnix-cli
  ];
}
