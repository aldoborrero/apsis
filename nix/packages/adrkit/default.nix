{ pkgs, ... }:
let
  modules = pkgs.importNpmLock.buildNodeModules {
    npmRoot = ./.;
    inherit (pkgs) nodejs;
  };
in
pkgs.writeShellScriptBin "adr" ''
  exec ${pkgs.nodejs}/bin/node ${modules}/node_modules/@adrkit/cli/dist/index.js "$@"
''
