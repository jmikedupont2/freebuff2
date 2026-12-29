# ISO report — PostgreSQL + pgvector + `zos-pgvector`

- Generated: 2026-12-22
- Scope: add the `zos-pgvector` PostgreSQL/pgvector plugin to the Nix-built live ISO
- Status: built and verified locally; no commit, push, deploy, or public publish performed

## Summary

The bootable Nix distribution ISO now ships with **PostgreSQL 18.7**, the
**pgvector 1.0.0** extension, and the **`zos-pgvector` FFI plugin**
(`libzos_pgvector.so`). The plugin is built reproducibly by Nix from
`crates/zos-pgvector`, installed into the live tool squashfs, and exposed
through a generated ISO-specific manifest.

## What changed

- `nix/bootstrap.nix`
  - Added `postgresWithPgvector = pkgs.postgresql.withPackages (ps: [ ps.pgvector ])`.
  - Added a `rustPlatform.buildRustPackage` derivation for `zos-pgvector` that filters out
    the crate's `target/` directory and uses `crates/zos-pgvector/Cargo.lock`.
  - Installed into the live tools squashfs:
    - `/usr/lib/libzos_pgvector.so`
    - `/usr/share/zos/plugins/zos-pgvector.manifest.json`
  - Added PostgreSQL/pgvector binaries and the plugin to the live tool closure.
  - Added the plugin crate source, original manifest, and docs under `/develop/`.
  - Added plugin paths and usage notes to `/README-DISK.txt`.
- `nix/chroot/boot-init.sh`
  - Generalized live-tools linking: `/run/tools/usr/{bin,lib,share}` entries are linked
    into `/usr`.
  - Boot banner now mentions PostgreSQL/psql and the plugin/manifest paths.
- `docs/ISO.md`
  - Documented PostgreSQL 18 + pgvector, `zos-pgvector`, and `/develop` contents.

## ISO contents verified

| Path | Found |
|---|---|
| `/usr/bin/postgres`, `psql`, `initdb`, `pg_ctl` | symlinks into `postgresql-and-plugins-18.7` |
| `/usr/lib/libzos_pgvector.so` | symlink to Nix-built plugin |
| `/usr/share/zos/plugins/zos-pgvector.manifest.json` | valid JSON, `name = zos-pgvector`, `version = 0.1.0` |
| pgvector extension files | `share/postgresql/extension/vector.control`, `vector--1.0.0.sql`, `lib/vector.so` |
| `/develop/crates/zos-pgvector/` | `Cargo.toml`, `Cargo.lock`, `README.md`, `src/lib.rs` |
| `/develop/deploy/zos-pgvector.manifest.json` | source manifest |
| `/develop/docs/ZOS_PGVECTOR.md` | plugin documentation |

## Verification

- Nix ISO build succeeded:
  - Output: `/nix/store/5vzi7c813mmylgyr9gw3vcpkdhd54hdc-freebuff2-distribution-0.1.0.iso`
  - Size: 665,845,760 bytes (635 MiB)
- Squashfs inspection confirmed PostgreSQL binaries, pgvector extension files,
  `libzos_pgvector.so`, and the ISO manifest.
- ISO inspection confirmed the `/develop` plugin source, manifest, and docs.
- Functional Postgres + pgvector test:
  - `CREATE EXTENSION vector` succeeded.
  - `vector` extension version: `1.0.0`.
  - Cosine-distance query returned `0.2857142857142857`.
- Built plugin FFI `about` call succeeded using Nix Python (matching the ISO glibc):
  - name: `zos-pgvector`
  - version: `0.1.0`
  - operations: `status`, `about`, `tile`, `config`, `health`, `init`, `embed`,
    `upsert`, `search`, `plan`, `estimate`, `mount`, `plocate`, `inodes`,
    `introspect`, `refresh`, `realtime`
- `sh -n nix/chroot/boot-init.sh` passed.

## Notes

- The host Python cannot load the Nix-built plugin directly because the plugin
  targets the ISO's Nix glibc (2.44); the FFI check was therefore run with Nix
  Python 3.14.10.
- The ISO is built locally and is not yet encrypted/published via
  `tools/publish-iso.sh`.
- The live ISO still boots via BIOS/El Torito; UEFI is not included.

---

## Live tile mount

This paste carries the `kant-tile/1` mount document below; the pastebin renders the live tile.

{
  "protocol": "kant-tile/1",
  "name": "iso-pgvector-report",
  "title": "ISO report \u2014 PostgreSQL + pgvector + zos-pgvector",
  "version": "0.1.0",
  "description": "ISO integration report: PostgreSQL 18.7, pgvector 1.0.0, zos-pgvector plugin build and verification.",
  "provider": {
    "kind": "exec",
    "command": [
      "/usr/bin/python3",
      "/home/mdupont/projects/freebuff2/tools/paste-tile.py",
      "--title",
      "ISO report \u2014 PostgreSQL + pgvector + zos-pgvector",
      "--paste",
      "20261222_175206_iso_report_postgresql_pgvector_zos_pgvector_e7uzobssuycr"
    ],
    "timeout_ms": 15000
  },
  "tags": [
    "iso",
    "nixos",
    "postgresql",
    "pgvector",
    "zos-pgvector",
    "report",
    "plugin",
    "paste",
    "tile"
  ],
  "source": "paste:20261222_175206_iso_report_postgresql_pgvector_zos_pgvector_e7uzobssuycr"
}
