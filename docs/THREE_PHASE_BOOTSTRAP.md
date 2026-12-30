# Three-phase bootstrap — chroot on the ISO, publish, rebuild

This is how freebuff2 bootstraps itself in three phases. The distribution disk
contains all binaries and tools needed to build the project (native ELF and
wasm), including Nix, Rust/Cargo, `wasm-ld`/`lld`, the C toolchain, make, git,
python3, and the full repository at `/develop`.

## Manage the phases with `zos bootstrap`

`zos bootstrap` manages the self-hosting bootstrap in phases from any working
directory. The repo defaults to `$ZOS_FREEBUFF2_DIR`, else
`~/projects/freebuff2`; pass `--dir DIR` to override it.

```bash
zos bootstrap status                      # phase state, ISO, ELF/wasm and next phase
zos bootstrap doctor                      # check scripts, tools and phase-1 ISO
zos bootstrap phase1                      # host Nix build
zos bootstrap phase2 [--iso ISO]          # rebuild inside the ISO chroot
zos bootstrap phase3 [--iso ISO] [--skip-publish]
                                          # publish to IPFS/Nora, rebuild from it
zos bootstrap all                         # phase1 -> phase2 -> phase3
```

Useful flags: `--dir DIR` (repo root), `--iso PATH` (override the phase-1 ISO),
`--out-root DIR` (override `publish/three-phase`), `--skip-publish` (phase 3
uses the local source archive, no network publish), and `--json` (for `status`
and `doctor`). The phases also have shell entry points:

```bash
tools/bootstrap-three-phase.sh status
tools/bootstrap-three-phase.sh doctor
tools/bootstrap-three-phase.sh phase1
```

## What is on the ISO

| Part | Path |
|---|---|
| Live initramfs root | `/bin/busybox`, `/bin/bash`, `/bootstrap/bin/{tcc,make}` |
| Repo source | `/develop/` (full flake, `flake.lock`, all crates, docs, tools, deploy manifests) |
| Seed sources | `/src/*.tar.*` + `SHA256SUMS` |
| Live tools (squashfs) | `/usr/bin` (Nix, rustc, cargo, lld, cc, make, git, python3, curl, jq, age, sops, wrangler, cloudflared, tofu, postgres, …) |
| Native ELF outputs | `/usr/lib/libzos_*.so`, `/usr/lib/libipfs_core.so`, `/usr/bin/zos-bootstrap`, `/usr/bin/zos-disk-usage`, `/usr/bin/cf-deploy` |
| wasm outputs | `/usr/share/freebuff2/wasm/*.wasm` |
| Plugin manifests | `/usr/share/zos/plugins/*.manifest.json` |
| Build entry points | `/bootstrap/in-distro-build.sh`, `/bootstrap/{bootstrap.sh,verify.sh}` |

The toolchain lives in `/nix/store` inside `/tools.squashfs`; `/init` links it
into `/nix/store` and `/usr/bin` on boot. Inside the chroot the same tree is
merged into the rootfs.

## Phase 1 — host Nix build

Build all outputs on the host with the flake:

```bash
nix build --no-link --print-out-paths \
  .#freebuff2-iso .#freebuff2-chroot .#freebuff2-wasm \
  .#freebuff2-site-data .#freebuff2-zos-plugins .#freebuff2-site-assets \
  .#zos-nora .#zos-ipfs-public .#zos-bootstrap .#zos-pipelight \
  .#zos-diagonalize .#zos-plantuml .#zos-repo-manager .#ipfs-core \
  .#zos-pgvector .#zos-disk-usage .#zos-disk-usage-wasm \
  .#cf-deploy .#cf-deploy-wasm
```

`tools/bootstrap-three-phase.sh phase1` does this and records the outputs in
`publish/three-phase/phase1/paths.txt` and `phase1/iso.txt`.

The ISO carries the complete `/develop` source tree and the build toolchain
(ELF + wasm outputs included). `freebuff2-chroot` is the same closure for a
plain chroot instead of a boot disk.

## Phase 2 — rebuild the flake in the chroot on top of the ISO

`tools/test-iso-chroot-rebuild.sh` extracts `/boot/initrd.img` and
`/tools.squashfs` from the ISO, merges them into a rootfs, mounts
`/proc /sys /dev`, and runs inside the chroot:

```sh
/bootstrap/in-distro-build.sh /develop /out
```

That script uses only distro tools (`nix`, `rustc`, `cargo`, `lld`/`wasm-ld`,
the C toolchain, make, git, python3) and builds the same flake targets with:

```sh
nix build --no-link --print-out-paths --option sandbox false \
  "path:$REPO#freebuff2-iso" ...
```

The rebuilt paths go to `/out/paths.txt`; the flat ELF and wasm outputs go to
`/out/elf/` and `/out/wasm/`. The host script copies them to
`publish/three-phase/phase2/`.

Or run one phase:

```bash
tools/bootstrap-three-phase.sh phase2
```

Notes:

- `/nix/store` must be writable inside the rootfs (it is on the live ISO and
  in the extracted rootfs).
- The chroot needs network/DNS for Nix to fetch the nixpkgs/rust-overlay
  flake inputs and cargo crates not already in its store. The live ISO starts
  DHCP; the host chroot script copies `/etc/resolv.conf`.
- All build tools themselves are already on the ISO; no host toolchain or
  host Nix store is used inside the chroot.

## Phase 3 — publish to IPFS/Nora, then rebuild with that

```bash
tools/bootstrap-three-phase.sh phase3
```

This:

1. Runs `tools/publish-public.sh ipfs nora` to publish the source archive to
   IPFS and the ipfs-public Worker, and the `freebuff2` crate to the Nora
   registry.
2. Adds every phase-2 ELF and wasm output to IPFS (`/api/ipfs/add`) and records
   the CIDs in `publish/three-phase/phase3/ipfs-artifacts.tsv`.
3. Downloads the published source archive from its public IPFS URL, verifies
   its SHA-256 against the local archive, extracts it as `/develop` in a fresh
   ISO chroot, and runs `/bootstrap/in-distro-build.sh` again.
4. Writes the second in-chroot build to `publish/three-phase/phase3/`.

Use `SKIP_PUBLISH=1` to rebuild without network publishing. It creates a fresh
source archive from git HEAD inside `publish/three-phase/phase3/published/`
(or uses `SOURCE_TAR=FILE` if set).

## Run all three phases

```bash
zos bootstrap all
# or:
tools/bootstrap-three-phase.sh all
```

Check progress between phases:

```bash
zos bootstrap status
# or:
tools/bootstrap-three-phase.sh status
```

Outputs:

```
publish/three-phase/phase1/paths.txt           host Nix outputs + ISO path
publish/three-phase/phase2/paths.txt           in-chroot rebuild on ISO
publish/three-phase/phase2/elf/                rebuilt ELF plugins/binaries
publish/three-phase/phase2/wasm/               rebuilt wasm plugins
publish/three-phase/phase3/ipfs-artifacts.tsv  published ELF/wasm CIDs
publish/three-phase/phase3/paths.txt           rebuild from published source
```

## GitHub Actions

`.github/workflows/three-phase-bootstrap.yml` runs the complete bootstrap in
one job on pushes to `main` and `workflow_dispatch`:

1. Install Nix and the host ISO extraction tools (`xorriso`, `squashfs-tools`,
   `cpio`), free disk space, and run `tools/bootstrap-three-phase.sh doctor`.
2. Phase 1: host Nix build of every flake target.
3. Phase 2: extract the ISO, chroot into its rootfs, and rebuild all targets
   with the distro toolchain.
4. Phase 3: by default run offline (`SKIP_PUBLISH=1`) and rebuild inside a
   fresh ISO chroot from a source archive of HEAD. Run the workflow manually
   with the `publish` input enabled on a runner that has the local IPFS API,
   SOPS registry, and wrangler to run the full IPFS/Nora publish first.
5. Upload the phase ELF/wasm outputs, `paths.txt`, logs, and `iso.txt` as the
   `freebuff2-three-phase-<sha>` artifact, and write the status table to the
   job summary.

The workflow needs no repository secrets for the default offline path.

## Live ISO

Boot the ISO (BIOS, serial console, user networking):

```bash
qemu-system-x86_64 -m 4096 -cdrom freebuff2-distribution-0.1.0.iso \
  -boot d -nographic -netdev user,id=n0 -device virtio-net-pci,netdev=n0
```

Inside the live system:

```sh
/bootstrap/verify.sh
/bootstrap/in-distro-build.sh /develop /out
cat /out/paths.txt
```

The live rootfs is the same initramfs extracted by the test script, so a
successful phase-2 chroot run exercises the same file layout as the ISO boot.
