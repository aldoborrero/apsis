{
  inputs,
  pkgs,
  ...
}@args:
let
  r = import ./rust.nix args;
in
pkgs.mkShell {
  name = "pyflows";
  RUST_SRC_PATH = "${r.rustSrc}/lib/rustlib/src/rust/library";
  packages =
    with pkgs;
    [
      # Python (pyflows Unmanic plugin)
      python313
      ruff
      mypy
      ffmpeg-full
      mkvtoolnix-cli

      r.toolchain
      (import ./packages/adrkit args)

      # Local dev orchestration: `process-compose up` starts a JetStream NATS for
      # the coordinator/worker and their integration tests (see process-compose.yaml).
      process-compose
      nats-server
    ]
    ++ r.webTools;

  shellHook = ''
    export PRJ_ROOT="$PWD"
    # Point apsis + its integration tests at the process-compose NATS.
    export NATS_URL="''${NATS_URL:-nats://127.0.0.1:4222}"
    export APSIS_TEST_NATS="''${APSIS_TEST_NATS:-$NATS_URL}"
  '';
}
