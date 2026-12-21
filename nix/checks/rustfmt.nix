args:
let
  r = import ../rust.nix args;
in
r.crane.cargoFmt {
  pname = "apsis-workspace";
  inherit (r.common) version doInstallCargoArtifacts;
  src = r.source [ ../../crates ] [ ../../rustfmt.toml ];
  cargoExtraArgs = "--all";
}
