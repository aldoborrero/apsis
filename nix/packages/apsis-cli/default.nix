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
    nativeCheckInputs = [ pkgs.python3 ] ++ map pkgs.lib.getBin r.mediaTools;
    nativeBuildInputs = [ pkgs.makeWrapper ];
    postInstall = ''
      wrapProgram "$out/bin/apsis" --prefix PATH : ${pkgs.lib.makeBinPath r.mediaTools}
    '';
    doInstallCheck = true;
    postInstallCheck = ''
      ffmpeg -nostdin -v error -f lavfi -i anullsrc=r=8000:cl=mono -t 0.1 -threads 1 -c:a flac "$TMPDIR/input.flac"
      mkvmerge -q -o "$TMPDIR/smoke.mkv" "$TMPDIR/input.flac"
      PATH= "$out/bin/apsis" inspect --media-v1 movie -- "$TMPDIR/smoke.mkv" > "$TMPDIR/result.json"
      python3 -c 'import json,sys; r=json.load(open(sys.argv[1])); assert r["ok"] and r["result"]["manifest"]["inventory"]["tracks"]' "$TMPDIR/result.json"
    '';
    meta = {
      description = "Read-only local media inspection and plan preview";
      license = pkgs.lib.licenses.mit;
      mainProgram = "apsis";
      platforms = pkgs.lib.platforms.linux;
    };
  }
)
