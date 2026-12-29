# Manual only. Not a flake output. See README.md before even preparing a run.
let
  inherit (builtins.getFlake (toString ../..)) inputs;
  pkgs = inputs.nixpkgs.legacyPackages.x86_64-linux;
  r = import ../../nix/rust.nix { inherit inputs pkgs; };
  shadow = r.packageSource [ ../../crates/shadow ] [ ];
  guest = r.crane.buildPackage (
    r.common
    // shadow
    // {
      pname = "shadow-ipc-guest";
      cargoArtifacts = null;
      postPatch = shadow.postPatch + ''
        install -Dm644 ${./guest.rs} crates/shadow/src/bin/shadow-ipc-guest.rs
      '';
      cargoExtraArgs = "--locked --offline -p apsis-shadow --bin shadow-ipc-guest";
      doCheck = false;
    }
  );
in
pkgs.testers.runNixOSTest {
  name = "shadow-ipc-bind";
  globalTimeout = 600;
  sshBackdoor.enable = false;
  nodes.machine = { lib, ... }: {
    environment.systemPackages = [ guest ];
    virtualisation = {
      cores = 2;
      memorySize = 2048;
      diskSize = 1024;
      graphics = false;
      vlans = lib.mkForce [ ];
      qemu.networkingOptions = lib.mkForce [ "-nic none" ];
      qemu.options = [ "-vga none" ];
      sharedDirectories = lib.mkForce { };
      useHostCerts = false;
      mountHostNixStore = false;
      useNixStoreImage = true;
      writableStore = false;
    };
  };
  testScript = ''
    machine.start()
    machine.wait_for_unit("multi-user.target")
    machine.succeed("test \"$(ls /sys/class/net)\" = lo && test ! -e /dev/dri && test ! -e /dev/nvidia0")
    machine.succeed("awk '$3 == \"9p\" || $3 == \"virtiofs\" {exit 1}' /proc/mounts")
    machine.succeed(
        "systemd-run --wait --collect --unit=shadow-ipc-bind "
        "-p PrivateNetwork=yes -p PrivateDevices=yes -p NoNewPrivileges=yes "
        "-p ProtectSystem=strict -p RestrictAddressFamilies=AF_UNIX "
        "-p LimitCORE=0 -p TasksMax=3 -p MemoryMax=128M "
        "-p RuntimeMaxSec=30 -p TimeoutStopSec=5 -p KillMode=control-group "
        "${guest}/bin/shadow-ipc-guest"
    )
    machine.shutdown()
  '';
}
