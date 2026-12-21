{ inputs, pkgs, ... }@args:
let
  r = import ../../rust.nix args;
  build = r.common // {
    pname = "apsis";
    cargoExtraArgs = "--locked -p apsis-coordinator -p apsis-worker --bins";
  };
in
r.crane.buildPackage (
  build
  //
    r.packageSource
      [ ../../../crates/engine ../../../crates/common ../../../crates/worker ../../../crates/coordinator ]
      [ ]
  // {
    cargoArtifacts = r.releaseDeps build;
    doCheck = false; # No daemon integration tests in a package build.
    meta = {
      description = "Apsis distributed media-transcode scheduler — coordinator and worker daemons";
      homepage = "https://github.com/aldoborrero/apsis";
      license = pkgs.lib.licenses.mit;
      mainProgram = "apsis-coordinator";
      platforms = pkgs.lib.platforms.linux;
    };
  }
)
