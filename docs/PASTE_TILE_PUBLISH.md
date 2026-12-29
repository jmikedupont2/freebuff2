# Paste → tile publishing (Cloudflare, GitHub Pages, Docker Hub)

`tools/publish-paste-tile.py` turns a Kant paste (or a local markdown file) into
a self-contained tile and prepares or publishes it to three targets:

- **Cloudflare Worker** — staged at `/tile/<slug>` and `/tiles/<slug>` via
  `cloudflare/assets/paste-tiles/<slug>/` plus the Worker route in
  `cloudflare/worker.js`.
- **GitHub Pages** — under `publish/paste-tiles/<slug>/`, copied by
  `tools/build-pages-site.py` into `tiles/<slug>/`, available after the normal
  Pages workflow runs at `https://jmikedupont2.github.io/freebuff2/tiles/<slug>/`.
- **Docker Hub** — a daemonless OCI layout under
  `publish/paste-tiles/<slug>/oci/`, using a static busybox `httpd` image, plus
  a matching `Dockerfile` for `docker build`.

## Basic flow

```bash
# 1. Post a report/file to the pastebin and build the tile locally
tools/publish-paste-tile.py \
  --post --file docs/ISO_PGVECTOR_REPORT.md \
  --name iso-pgvector-report \
  --title "ISO report — PostgreSQL + pgvector + zos-pgvector" \
  --description "ISO integration report" \
  --keywords "iso,nixos,postgresql,pgvector,report" \
  --targets cloudflare,github,dockerhub \
  --install-local-tile

# 2. Or build from an existing paste id/URL
tools/publish-paste-tile.py \
  --paste 20261222_175206_iso_report_postgresql_pgvector_zos_pgvector_e7uzobssuycr \
  --name iso-pgvector-report \
  --targets cloudflare,github,dockerhub
```

Without `--publish`, only local build/staging happens; no external service is
changed. The live local tile is installed into the pastebin tile mounts by
`--install-local-tile` and served at:

- `http://127.0.0.1:8090/tile/<slug>`
- public pastebin: `https://solana.solfunmeme.com/pastebin/tile/<slug>`
- local paste-tile index: `http://127.0.0.1:8090/tile/paste-tiles`
- web indexes: Worker `/tiles` and GitHub Pages `tiles/index.html`

Add `--live-paste` to post a second paste containing the report plus its
`kant-tile/1` mount document. The pastebin detects the embedded mount document
and renders the live tile on the paste page; the new paste id, CID, and URL are
stored under `live_paste` in `tile.json` and the publish record.

## Publishing externally

Add `--publish` to execute the target-side publish:

```bash
tools/publish-paste-tile.py --paste <id> --name <slug> \
  --targets cloudflare,github,dockerhub --publish
```

- **Cloudflare** runs `wrangler deploy` in `cloudflare/` with the Cloudflare
  token/account extracted from `KANT_SOPS_REGISTRY`
  (`/mnt/data1/kant/pastebin/.sops/registry.sops.yaml`).
- **GitHub** creates one commit on `main` through the GitHub Git Data API using
  `gh` auth. The commit adds/updates `publish/paste-tiles/<slug>/`, which
  triggers the existing `cloudflare.yml` workflow to publish the Pages copy and
  the Worker copy.
- **Docker Hub** uses `skopeo copy` with the current Docker credential file
  (`~/.docker/config.json`) and pushes the OCI layout. The image defaults to
  `docker.io/<docker-user>/freebuff2-paste-tiles:<slug>`; override with
  `DOCKERHUB_USER`, `DOCKERHUB_REPOSITORY`, and `--docker-tag`.

Environment overrides: `PASTEBIN_BASE`, `PASTE_TILE_BUSYBOX` (static busybox
path), `KANT_SOPS_REGISTRY`, `GITHUB_REPOSITORY`, `PASTE_TILE_GITHUB_BRANCH`,
`DOCKERHUB_USER`, `DOCKERHUB_REPOSITORY`.

## Files produced

`publish/paste-tiles/<slug>/`:

| File | Purpose |
|---|---|
| `index.html` | self-contained tile page rendered from the paste markdown |
| `report.md` | original paste body/source |
| `tile.json` | `kant-tile/1` metadata, paste id/CID, and target URLs |
| `mount.json` | live tile mount document for the local tile server |
| `live-paste.md` | report plus the mount document, posted by `--live-paste` |
| `Dockerfile` | `busybox:httpd` image recipe |
| `oci/` | daemonless OCI image layout (`skopeo inspect oci:...:<tag>`) |

`publish/paste-tile-<slug>.json` records the paste id/CID, local tile URL,
target state, and whether external publishing was requested.

## Runtime tile files

- `tools/paste-tile.py` — the reusable `kant-tile/1` exec renderer and markdown
  renderer. It fetches the paste from `/raw/<id>` (default
  `http://127.0.0.1:8090`) or reads `--file`.
- `cloudflare/worker.js` — serves `/tile/<slug>` and `/tiles/<slug>` from
  `/paste-tiles/<slug>/index.html`, and `/paste-tiles.json` for the index.
- `tools/build-pages-site.py` — copies `publish/paste-tiles/*/` into
  `tiles/<slug>/` and writes `tiles.json`.
- `tools/stage-cloudflare.sh` — copies the same tiles into
  `cloudflare/assets/paste-tiles/`.

## Example for the ISO report

- Live tile paste:
  `http://127.0.0.1:8090/paste/20261222_180126_iso_report_postgresql_pgvector_zos_pgvector_live_ghtoposlyvxk`
- Live tile paste CID:
  `bafkreightoposlyvxkqjidrvjp233etmdhngiff437n344v2s66mchwnp4`
- Paste:
  `http://127.0.0.1:8090/paste/20261222_175206_iso_report_postgresql_pgvector_zos_pgvector_e7uzobssuycr`
- Paste CID:
  `bafkreie7uzobssuycric2v7y5hdfq5stmxn4bmbkyc6ibowlpufsgglnl4`
- Live local tile:
  `http://127.0.0.1:8090/tile/iso-pgvector-report`
- Local tile index:
  `http://127.0.0.1:8090/tile/paste-tiles`
- Local mounts index:
  `http://127.0.0.1:8090/tiles`
- Staged Cloudflare URL:
  `https://freebuff2-ipfs-public.purple-fire-b881.workers.dev/tile/iso-pgvector-report`
- Staged GitHub Pages URL:
  `https://jmikedupont2.github.io/freebuff2/tiles/iso-pgvector-report/`
- Docker image:
  `docker.io/h4ckermike/freebuff2-paste-tiles:iso-pgvector-report` (OCI layout
  built; not pushed)
