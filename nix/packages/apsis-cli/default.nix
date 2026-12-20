{
  inputs,
  pkgs,
  ...
}: let
  inherit (pkgs) lib;
  rust = inputs.fenix.packages.${pkgs.stdenv.hostPlatform.system}.stable.toolchain;
  platform = pkgs.makeRustPlatform {
    cargo = rust;
    rustc = rust;
  };
in
  platform.buildRustPackage {
    pname = "apsis-cli";
    version = "0.0.0";
    src = lib.fileset.toSource {
      root = ../../..;
      fileset = lib.fileset.unions [../../../Cargo.toml ../../../Cargo.lock ../../../crates];
    };
    cargoLock.lockFile = ../../../Cargo.lock;
    cargoBuildFlags = ["-p" "apsis-cli"];
    cargoTestFlags = ["-p" "apsis-cli"];
    nativeCheckInputs = [pkgs.python3 (lib.getBin pkgs.ffmpeg-headless)];
    nativeBuildInputs = [pkgs.makeWrapper];
    postInstall = ''
      wrapProgram "$out/bin/apsis" --prefix PATH : ${lib.makeBinPath [pkgs.ffmpeg-headless]}
    '';
    meta = {
      description = "Read-only local media inspection and plan preview";
      license = lib.licenses.mit;
      mainProgram = "apsis";
      platforms = lib.platforms.linux;
    };
  }
