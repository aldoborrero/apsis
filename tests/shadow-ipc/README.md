# Manual Linux peer-binding fixture — not approved to run

This is a test of the #27 `ipc::Remote::bind` boundary only, not a running
shadow service or S1. It is not a flake output, package, Cargo target in the
checkout, or default check. Only the test derivation copies `guest.rs` into
its private `apsis-shadow` source as a new binary. Never run it on the host,
via an interactive driver, or against an existing machine.

## Proposed invocation (separate approval required)

From the root of a clean, reviewed Git checkout at the approved revision,
on an isolated, offline x86_64-linux Nix builder with KVM and sandboxing:

```sh
nix build --impure --offline --no-write-lock-file --no-link -L \
  --option allow-import-from-derivation false --option builders '' \
  --option sandbox true --max-jobs 1 --cores 2 --option timeout 900 \
  --expr 'import ./tests/shadow-ipc/vm.nix'
```

`--impure` resolves the local checkout for `getFlake`; use no overrides,
extra sandbox mounts, remote builders, host sockets, secrets or media.
Require enforced host network isolation, **not** just `--offline`: missing
fixed-output inputs can still cause fetch attempts. Before authorization,
review the exact source tree, `flake.lock`, `Cargo.lock`, test derivation and
input closure. Require all build prerequisites already local, including
locked nixpkgs/NixOS, Linux, QEMU, Python test driver, Crane, Fenix toolchain,
`nix/rust.nix` workspace manifests, shadow source and the workspace vendor
graph (including async-nats; no server). Building or fetching missing inputs
needs separate review. A cached result is not a new execution; require an
unrealized test output and fresh driver logs. No rebuild or retry by default.

## What the test requires

One disposable guest, no NIC/VLAN, VGA, GPU passthrough, SSH backdoor,
shared directory or host store mount. A read-only EROFS image contains the
NixOS closure, not the host store. The trusted NixOS test driver controls
root over virtio console; QEMU monitor and control sockets are host-local.
Before launch the test checks loopback only, no common GPU nodes and no
9p/virtiofs mounts. A transient systemd unit has private devices and network,
AF_UNIX only, no privilege gain, strict filesystem protection and no cores.

The guest root launcher starts one controller (UID/GID 30001) and one role
at a time (30002 coordinator, 30003 reader), with empty environments and
no supplementary groups. Reserve those numeric identities exclusively.
Trust the guest kernel, launcher, fixed identity mapping, unreaped child PIDs
and private pipes for pins and synchronization. The role itself listens in
the private abstract Unix namespace; the controller connects directly. No
launcher socketpair, descriptor transfer, fork after connection or PID learned
from the data channel. Each role checks the controller's kernel credentials.

For each role, require one accepted bind then four refusals on fresh streams:
wrong PID, UID, GID separately and an already expired deadline. Each uses a
fresh random channel ID. Require the role to observe EOF without data after
explicit drop or refusal **before** the next case or controller exit. Any
byte, timeout, unexpected result or unsuccessful process exit fails the test.
The permit and body are inert placeholders. This does not test `serve`, a
live deadline, in-flight cancellation, stop confirmation, descriptor custody
under attack, supervisor fencing, broker permissions or isolation of a real
deployment. The disabled entry point and T006/T007 remain unchanged.

## Grant, costs and release

Apply the [013 decision gates](../../specs/013-shadow-library-evaluation/quickstart.md).
Name the owner, operator, stop owner, builder, exact pins, one invocation,
expiry/revocation, resource and write budgets, cleanup authority and sanitized
evidence readers/deletion deadline. No broker, infrastructure change, media,
probes, GPU, rehearsal or subsequent phase. No execution on missing evidence.

- Guest: 2 vCPU, 2048 MiB RAM, 1024 MiB writable disk setting **plus** the
  separate store image. Boot, transient unit state, journal, pipes and sockets
  are disposable. Unit: three tasks, 128 MiB, 30 s runtime, 5 s stop timeout,
  control-group kill. Peer read timeout 5 s. Driver timeout 600 s.
- Host: authorize Nix store/database and log writes, build scratch, temporary
  store image, guest disk, test-driver state, sockets and test output. No
  result link. Require separately enforced CPU, memory, disk and wall limits
  sized for the reviewed closure, image generation and QEMU overhead. Neither
  guest disk size nor `--cores` bounds host usage; Nix timeout is per build.
  Proposed outer ceiling: 30 minutes including teardown, no extension.
- On error, drift or expiry stop the build and fence the builder. Verify guest,
  QEMU, driver, process groups and sockets are gone even on success. Under the
  cleanup grant destroy only the named disposable builder state and images;
  Nix logs, inputs and outputs can persist beyond scratch cleanup. No global
  store pruning. Retain only approved sanitized pins, counts and stop/release
  evidence. If release is uncertain, keep isolated and escalate; do not retry.
