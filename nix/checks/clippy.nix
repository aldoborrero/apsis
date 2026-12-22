args:
let
  r = import ../rust.nix args;
  build = r.common // {
    pname = "apsis-workspace";
    CARGO_PROFILE = "dev";
    cargoExtraArgs = "--locked --workspace --all-targets";
  };
in
r.crane.cargoClippy (
  build
  // {
    cargoArtifacts = r.crane.buildDepsOnly (
      build
      // {
        doCheck = false;
        buildPhaseCargoCommand = "cargoWithProfile check ${build.cargoExtraArgs}";
      }
    );
    cargoClippyExtraArgs = "-- -D warnings";
  }
)
