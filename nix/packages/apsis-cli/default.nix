{ inputs, pkgs, ... }@args:
let
  r = import ../../rust.nix args;
  build = r.common // {
    pname = "apsis-cli";
    cargoExtraArgs = "--locked -p apsis-cli";
  };
in
r.crane.buildPackage (
  build
  //
    r.packageSource
      [ ../../../crates/engine ../../../crates/cli ]
      [ ../../../crates/cli/tests/contract.py ]
  // {
    cargoArtifacts = r.releaseDeps build;
    # Keep the existing black-box Cargo contract suite in the package itself.
    doCheck = true;
    nativeCheckInputs = [
      pkgs.python3
      (pkgs.lib.getBin pkgs.ffmpeg-headless)
    ];
    nativeBuildInputs = [ pkgs.makeWrapper ];
    postInstall = ''
      wrapProgram "$out/bin/apsis" --prefix PATH : ${pkgs.lib.makeBinPath [ pkgs.ffmpeg-headless ]}
    '';
    doInstallCheck = true;
    postInstallCheck = ''
      ffmpeg -nostdin -v error -f lavfi -i color=size=64x64:rate=1 -frames:v 1 -threads 1 -c:v ffv1 "$TMPDIR/smoke.mkv"
      PATH= "$out/bin/apsis" inspect -- "$TMPDIR/smoke.mkv" > "$TMPDIR/result.json"
      python3 -c 'import json,sys; r=json.load(open(sys.argv[1])); assert r["ok"] and r["result"]["video"]["codec"] == "ffv1"' "$TMPDIR/result.json"
    '';
    meta = {
      description = "Read-only local media inspection and plan preview";
      license = pkgs.lib.licenses.mit;
      mainProgram = "apsis";
      platforms = pkgs.lib.platforms.linux;
    };
  }
)
