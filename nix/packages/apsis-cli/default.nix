{
  inputs,
  pkgs,
  ...
}: let
  inherit (pkgs) lib;
  rust = inputs.fenix.packages.${pkgs.stdenv.hostPlatform.system}.stable.toolchain;
  tools = [pkgs.ffmpeg-headless pkgs.mkvtoolnix-cli];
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
    nativeCheckInputs = [pkgs.python3] ++ map lib.getBin tools;
    nativeBuildInputs = [pkgs.makeWrapper];
    postInstall = ''
      wrapProgram "$out/bin/apsis" --prefix PATH : ${lib.makeBinPath tools}
    '';
    meta = {
      description = "Read-only local media inspection and plan preview";
      license = lib.licenses.mit;
      mainProgram = "apsis";
      platforms = lib.platforms.linux;
    };
  }
