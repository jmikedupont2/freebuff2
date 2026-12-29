# Distribution disk — bootable live ISO

`nix/bootstrap.nix` has a third mode, `iso`, that builds
`freebuff2-distribution-<version>.iso`: a BIOS/El Torito bootable live disk
containing the Nix-built bootstrap rootfs (as the initramfs), the Linux kernel,
the development tree, and all bootstrap sources.

## What is on the ISO

| Path | Contents |
|---|---|
| `/boot/vmlinuz` | Nix kernel (`pkgs.linuxPackages.kernel`, 6.18.68) |
| `/boot/initrd.img` | gzip cpio initramfs = the bootstrap rootfs + `/develop` + `/init` + NIC/CD/squashfs modules + minimal kmod |
| `/tools.squashfs` | compressed live tool layer; `/init` mounts it at `/run/tools` and links its Nix store paths into `/nix/store` and its `usr/{bin,lib,share}` entries into `/usr` |
| `/boot/isolinux/` | syslinux `isolinux.bin`, `ldlinux.c32`, `isolinux.cfg` |
| `/develop/` | repo tools, docs, `nix/bootstrap.nix`, `src/`, `assets/`, `README.md`, `Cargo.toml`, and `publish/*-latest.json` manifests |
| `/README-DISK.txt` | boot/layout/use instructions |

Inside the booted live system the same tree is available:

- `/bin/busybox`, `/bin/bash`, `/bootstrap/bin/{tcc,make}` — runnable seed stack
- `/usr/bin/` — live deploy/development tools mounted from `/tools.squashfs`
  at `/run/tools` and linked into `/usr/bin`: `curl`, `jq`, `git`, `python3`,
  `age`, `sops`, `wrangler` + `node`/`npm`, `cloudflared`, `tofu` (OpenTofu;
  Terraform is not included), `ssh`, `scp`, `rsync`, `openssl`, `gpg`,
  `zstd`, `zip`/`unzip`, `file`, `ps`, `ip`, `ss`, `wget`, `modprobe` and
  related tools
- PostgreSQL 18 + pgvector — `initdb`, `postgres`, `pg_ctl`, `psql`,
  `createdb`, `createuser` and related commands; `CREATE EXTENSION vector` is
  available from the bundled pgvector extension
- `zos-pgvector` FFI plugin — `/usr/lib/libzos_pgvector.so` with manifest
  `/usr/share/zos/plugins/zos-pgvector.manifest.json`; the crate source,
  manifest, and docs are also in `/develop/crates/zos-pgvector`,
  `/develop/deploy/zos-pgvector.manifest.json`, and `/develop/docs/ZOS_PGVECTOR.md`
- `/etc/ssl/certs/ca-certificates.crt` — CA bundle wired to the live environment
- `/lib/modules/<kernel>` — NIC, CD-ROM, loop, and squashfs modules; `/init`
  mounts the ISO, mounts `tools.squashfs`, and starts DHCP on the first
  non-loopback interface
- `/src/*.tar.*` + `SHA256SUMS` — all 19 source packages
- `/bootstrap/bootstrap.sh` and `/bootstrap/verify.sh` — chroot-tested stages
- `/develop/` — development tooling, docs, and the `zos-pgvector` crate source and manifest
- `/bootstrap/env.sh` sets `PATH=/bootstrap/bin:/usr/bin:/bin`, `CC=tcc`

The initramfs is a gzip cpio archive, so host-side inspection/extraction is:

```bash
gzip -dc /boot/initrd.img | cpio -idmv
```

## Build and check

```bash
# build the ISO with Nix
nix build --impure --no-link --print-out-paths \
  -f nix/bootstrap.nix --argstr version 0.1.0 --argstr mode iso

# inspect ISO contents and El Torito boot record (xorriso from Nix)
XORRISO=$(nix eval --raw nixpkgs#xorriso.outPath)/bin/xorriso
$XORRISO -indev publish/iso/freebuff2-distribution-0.1.0.iso -find / -maxdepth 3 -type f
$XORRISO -indev publish/iso/freebuff2-distribution-0.1.0.iso -report_el_torito plain
```

Boot in QEMU (BIOS, serial console, user networking):

```bash
qemu-system-x86_64 -m 2048 -cdrom freebuff2-distribution-0.1.0.iso \
  -boot d -nographic -netdev user,id=n0 -device virtio-net-pci,netdev=n0
```

The init spawns interactive shells on `/dev/tty1` and `/dev/ttyS0`; over
`-nographic`, use the serial shell. It loads NIC modules and starts DHCP on
the first non-loopback interface. Run:

```sh
/bootstrap/verify.sh
/bootstrap/bootstrap.sh all
curl -fsS https://ipfs-public.jmikedupont2.workers.dev/ | head
```

## Encrypt and publish

```bash
tools/publish-iso.sh
```

The script builds the ISO, checks its file list and El Torito record with
xorriso, age-encrypts the ISO to the shared recipient, splits the ciphertext
with `split -b 20M`, publishes all chunks + manifest to `kant-ipfs` and the
`ipfs-public` Worker, verifies every public chunk, and verifies a public
reassembly/decryption roundtrip against the local ISO SHA-256. The release
record is committed as `publish/iso-latest.json`.

## Limits

- BIOS/El Torito boot via syslinux; UEFI boot is not yet included.
- The live rootfs is a RAM initramfs (~270 MB uncompressed) and the tool layer
  is a separate squashfs mounted from the ISO; use at least 2 GB RAM for the
  QEMU example.
- Seeded development compiler is TinyCC; GCC/glibc/binutils sources are on
  the disk for a later bootstrap stage. Rust is not bundled.
- Terraform is not bundled; the terrars/OpenTofu path uses `tofu`.
- zos, portd, pastebin, and terrars service sources are not in this repo;
  the ISO includes the surrounding network and deploy tools.
