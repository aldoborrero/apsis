{ pkgs, ... }@args:
let
  r = import ../rust.nix args;
  build = r.common // {
    pname = "apsis-engine";
    cargoExtraArgs = "--locked -p apsis-engine --features probe-exec";
  };
in
r.crane.cargoTest (
  build
  // {
    cargoArtifacts = r.releaseDeps build;
    nativeCheckInputs = [ (pkgs.lib.getBin pkgs.ffmpeg-headless) ];
  }
)
