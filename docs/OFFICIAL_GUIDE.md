# Official guide: boot the Nix ISO, deploy a Cloudflare site, and share packages and rooms

Date: 2026-12-23
Status: current
Applies to: `freebuff2-distribution` live ISO, `ipfs-public` Cloudflare Worker,
Kant relay rooms, loader, and encrypted bootstrap packages.

This guide shows one path from start to finish:

1. Get the Nix live ISO and boot it.
2. Deploy a Cloudflare site from the ISO or from GitHub Actions.
3. Publish a public package and a private package.
4. Share files and chat in a public room and a private room.
5. Use the "static" room form with no relay, and add relays or plugins
   through the invite or the relay pool.

All commands use only tools that are in the repo or on the ISO.
Do not put a token, an invite link, or an age private key in git or in a paste.

## What is on the ISO

`freebuff2-distribution-0.1.0.iso` is a BIOS/El Torito live disk.
It has:

- `/boot/vmlinuz`, `/boot/initrd.img`, `/boot/isolinux/`
- `/tools.squashfs` — the live tool layer. It mounts at `/run/tools` and is
  linked into `/usr/bin`.
- `/develop/` — the full repo tree: `flake.nix`, `flake.lock`, crates, docs,
  tools, src, assets, nix, deploy, and publish manifests.
- `/src/*.tar.*` — bootstrap source packages.
- `/bootstrap/` — chroot bootstrap, verify, and in-distro rebuild scripts.

Tools that are available after boot: `nix`, `rustc`, `cargo`, `lld`/`wasm-ld`,
C compiler/binutils, `make`, `pkg-config`, `curl`, `jq`, `git`, `python3`,
`age`, `sops`, `wrangler` + `node`/`npm`, `cloudflared`, `tofu`, `ssh`,
`scp`, `rsync`, `openssl`, PostgreSQL 18 + pgvector, and all native ELF
plugins + wasm plugins from this repo.

Limits:

- BIOS boot only. UEFI is not included.
- Use 4 GB RAM or more (the initramfs plus live tool layer carry the build
  toolchain and all ELF/wasm outputs).
- The in-distro rebuild needs network access for flake inputs and cargo crates
  not already in the chroot store. See `docs/THREE_PHASE_BOOTSTRAP.md`.

## 1. Get the ISO

### Option A: use the published ISO (age-encrypted)

The live ISO is published as age ciphertext in 12 chunks on the
`ipfs-public` Worker. The plaintext manifest is public:

```
https://ipfs-public.jmikedupont2.workers.dev/ipfs/bafkreifkncetecf7i2htuijpkwxg5nnq3jwmxymespdjen6zfo6vx4bqee
```

SHA-256 of that manifest: `aa68893208bf468f3a212f55ae6eb5b0da6ccbe18493c69237d92bbd5bf03021`
(7,424 bytes).

The manifest lists each chunk with `cid`, `bytes`, `sha256` and `url`.
It also lists the age recipient (`age1qauw7...`) and the plaintext ISO
SHA-256 (`981a8547...`).

Reassemble and decrypt on the machine that has the matching age key:

```sh
# Download every chunk in index order from the manifest.
# Keep the chunk files in one directory, for example ./chunks.
cat chunks/*.part-* > freebuff2-distribution-0.1.0.iso.age

# Check the ciphertext digest against manifest.ciphertext.sha256.
sha256sum freebuff2-distribution-0.1.0.iso.age

age -d -i ~/.config/sops/age/keys.txt \
  freebuff2-distribution-0.1.0.iso.age \
  > freebuff2-distribution-0.1.0.iso

# Check the plaintext digest against manifest.iso.sha256.
sha256sum freebuff2-distribution-0.1.0.iso
```

The ciphertext is public. Only the holder of the age private key can decrypt
it. To give the ISO to a partner, send them the manifest URL and their own
age private key (or re-encrypt the ISO to their recipient).

### Option B: build your own ISO with Nix

Do this on a host with Nix:

```sh
nix build --impure --no-link --print-out-paths \
  -f nix/bootstrap.nix --argstr version 0.1.0 --argstr mode iso
```

The result is a plain ISO file. To also verify its contents and El Torito
boot record:

```sh
XORRISO=$(nix eval --raw nixpkgs#xorriso.outPath)/bin/xorriso
$XORRISO -indev result -find / -maxdepth 3 -type f
$XORRISO -indev result -report_el_torito plain
```

To publish that ISO again with encryption and chunks:

```sh
tools/publish-iso.sh
```

The script needs `curl`, `jq`, `python3`, `sha256sum`, `git`, `nix`, `age`,
`age-keygen`, `split`, `sops` and `wrangler`. It writes the release record to
`publish/iso-latest.json`.

## 2. Boot the ISO

### In QEMU (BIOS, serial console)

```sh
qemu-system-x86_64 -m 2048 \
  -cdrom freebuff2-distribution-0.1.0.iso \
  -boot d -nographic \
  -netdev user,id=n0 -device virtio-net-pci,netdev=n0
```

### On a real machine

Write the ISO to a USB stick and boot from it in BIOS/legacy mode.

### First checks inside the live system

The init starts interactive shells on `/dev/tty1` and `/dev/ttyS0` (the serial
console in the QEMU command). It loads NIC modules and starts DHCP on the first
non-loopback interface. Then run:

```sh
/bootstrap/verify.sh
/bootstrap/bootstrap.sh all
curl -fsS https://ipfs-public.jmikedupont2.workers.dev/ | head
```

`/develop` has the repo docs and tools. The network uses DHCP, so the live
system can reach Cloudflare, GitHub, and the IPFS worker.

## 3. Deploy a Cloudflare site

The site is the `ipfs-public` Worker. It is one Worker that serves:

| Route | Purpose |
| --- | --- |
| `/` and `/api/list` | List of published CIDs (the asset manifest) |
| `/ipfs/<cid>` | File bytes from the asset manifest |
| `/relay/*` | Kant room relay (Durable Object `Room`, SQLite-backed) |
| `/loader` | Loader room page (invite in the URL fragment) |
| `/chat` | Rust/WASM chat page (`assets/chat.js` + `ipfs-core.wasm`) |
| `/selfhost` | Self-hosted board: code, git, chat, issues, comments, likes |
| `/aggregator`, `/artifacts.json`, `/report` | Artifact registry and deployment report |
| `/tile/<slug>`, `/tiles` | Published paste tiles |

You need a Cloudflare account with Workers enabled. If you keep the relay,
your plan must also allow Durable Objects.

### Option A: deploy from GitHub Actions (no local build)

1. Fork or clone `https://github.com/jmikedupont2/freebuff2` on GitHub.
2. Create an API token: Cloudflare dashboard → My Profile → API Tokens →
   Create Token → **Edit Cloudflare Workers** template.
3. In the GitHub repo, open Settings → Secrets and variables → Actions and add:
   - `CLOUDFLARE_API_TOKEN` — the token
   - `CLOUDFLARE_ACCOUNT_ID` — your account ID
4. Optional, under Variables:
   - `CLOUDFLARE_WORKER_NAME` — default `ipfs-public`. Set a new name, for
     example `freebuff2-ipfs-public`, so you do not overwrite an existing
     Worker and its manifest.
5. Push to `main`, or run the workflow manually:
   Actions → **Build Rust/WASM and deploy Cloudflare Worker** → Run workflow.

The workflow builds everything from scratch with Nix — no toolchain is taken
from the runner image:

- `nix build` of every flake output (`tools/build-nix-dist.sh`): the native
  Rust crates (each running its own `cargo test` in the Nix sandbox), the
  wasm32 plugins, the nix-built site data and zos plugin set, the NixOS
  chroot closure and the bootstrap ISO. The result is uploaded as the
  `freebuff2-nix-dist-<sha>` artifact.
- `nix develop -c …` for the builds the flake does not package (the root
  `ipfs-public` server, `kant-share`) and for `tools/build-wasm.sh`, using
  the same pinned rustc/cargo/wasm-ld the flake packages build with.

It then stages `cloudflare/assets/`, deploys the Worker, verifies that the
zos bootstrap (`zos-bootstrap` plugin, spore binary and manifest) is in the
deployed registry, and publishes a static mirror to GitHub Pages. If the two
Cloudflare secrets are not set, the build and tests still run, and the deploy
step is skipped.

Verify after deploy (replace `<worker>` with your Worker host):

```sh
WORKER="https://<worker>.<your-subdomain>.workers.dev"
curl -fsS "$WORKER/" | jq .
curl -fsS "$WORKER/relay/health" | jq .
```

A fresh install with an empty manifest returns:

```json
{"service":"zos ipfs public","count":0,"cids":[]}
```

`/relay/health` returns `ok: true`.

### Option B: deploy from the booted ISO

The ISO has `git`, `node`, `npm`, `wrangler`, `python3`, `age` and `sops`.
The repo has a tracked, prebuilt `assets/ipfs-core.wasm`, so you do not need
Rust on the live system.

```sh
git clone https://github.com/jmikedupont2/freebuff2.git
cd freebuff2

# Stage the assets. This copies the built WASM core and the board assets
# into cloudflare/assets/ and regenerates the artifact registry and report.
tools/stage-cloudflare.sh

# Authenticate. Use a token, not a login prompt, on the live system.
export CLOUDFLARE_API_TOKEN="<your Workers token>"
export CLOUDFLARE_ACCOUNT_ID="<your account id>"

cd cloudflare
wrangler deploy --config wrangler.toml
```

Change `name` in `cloudflare/wrangler.toml` first if you do not want the name
`ipfs-public`. Do not commit the token.

Check the site:

```sh
WORKER="https://<worker>.<your-subdomain>.workers.dev"
curl -fsS "$WORKER/" | jq .
curl -fsS "$WORKER/relay/health" | jq .
curl -fsS -o /dev/null -w '%{http_code}\n' "$WORKER/chat"
curl -fsS -o /dev/null -w '%{http_code}\n' "$WORKER/loader"
curl -fsS -o /dev/null -w '%{http_code}\n' "$WORKER/selfhost"
```

### Deploy without the relay (no Durable Objects)

If you only need the IPFS gateway:

- In `cloudflare/worker.js`, remove the `handleRelay`/`Room` import,
  `export { Room };`, and the `/relay` routing branch.
- In `cloudflare/wrangler.toml`, remove the `[[durable_objects.bindings]]` and
  `[[migrations]]` blocks.

Then run `wrangler deploy --config wrangler.toml` again.

### Put your own file at `/ipfs/<cid>`

The Worker serves only CIDs that are in `assets/manifest.json` and present in
`assets/files/<cid>`. To add one file yourself on a non-Nix host:

```sh
# 1. Compute the CID with any IPFS tool or the repo's native helper.
#    With a local IPFS API:
curl -fsS -X POST --data-binary @myfile http://127.0.0.1:8094/api/ipfs/add
# {"cid":"bafkrei..."}

# 2. Add the bytes and the manifest entry.
CID="bafkrei..."
install -m 644 myfile "cloudflare/assets/files/$CID"
python3 - "$CID" myfile application/octet-stream <<'PY'
import hashlib, json, os, sys
cid, path, mime = sys.argv[1:4]
data = open(path, "rb").read()
p = "cloudflare/assets/manifest.json"
m = json.load(open(p, encoding="utf-8"))
m[cid] = {"bytes": len(data), "sha256": hashlib.sha256(data).hexdigest(), "type": mime}
tmp = p + ".tmp"
json.dump(m, open(tmp, "w", encoding="utf-8"), separators=(",", ":"), sort_keys=True)
os.replace(tmp, p)
PY

# 3. Redeploy and verify the bytes.
wrangler deploy --config cloudflare/wrangler.toml
curl -fsS "https://<worker>/ipfs/$CID" -o /tmp/got.bin
sha256sum myfile /tmp/got.bin
```

On the reference host, `tools/publish-public.sh` does these steps together
with `kant-ipfs` and SOPS credentials. For the full standalone deploy
instructions, see `docs/DEPLOY_IPFS_GATEWAY_CF.md`.

## 4. Publish packages: public and private

There are two kinds of packages:

- **Public package**: bytes are readable by anyone.
- **Private package**: the manifest is public, the bytes are age ciphertext,
  and only the holder of the age private key can decrypt.

### 4.1 Public package (source archive and crate)

On a host with Nix and the repo tools:

```sh
# Runs: git archive HEAD -> IPFS add -> Worker assets + manifest -> deploy
#       -> cargo publish to Nora -> crate download -> IPFS + Worker
tools/publish-public.sh
```

This writes `publish/latest.json`. A public package entry has `cid`, `bytes`,
`sha256` and `url`.

The current reference source archive is:

```
https://ipfs-public.jmikedupont2.workers.dev/ipfs/bafkreicmls2psfcgh2ic7kjkr7zeramnfl2ey3a2zffxxmi25j67bwhune
```

The freebuff2 Worker also serves a machine-readable registry:

```
https://freebuff2-ipfs-public.purple-fire-b881.workers.dev/artifacts.json
```

Each entry has the artifact CID, a `/ipfs/<cid>` URL, a Nix expression under
`/nix/<name>.nix`, and git links pinned to the commit.

Share a public package with a partner by sending one line:

```
File:  <name>
URL:   https://<worker>/ipfs/<cid>
SHA:   <sha256>
Fetch: curl -fsS <url> -o <name> && sha256sum <name>
```

### 4.2 Private packages (age-encrypted, per-package)

The bootstrap package set encrypts each source, binary and support package to
one age recipient. The manifest stays public metadata.

```sh
# Build the Nix package set, age-encrypt every package, split large
# ciphertexts to 20 MiB chunks, publish all chunks and one package index
# manifest to IPFS + the Worker, deploy, and verify a decrypt roundtrip.
tools/publish-bootstrap-packages.sh
```

The current package index manifest is:

```
https://ipfs-public.jmikedupont2.workers.dev/ipfs/bafkreicrqgtb3xgklolulw55oi6rzmkeo3t2ahfganccnddwdup3reikf4
```

It lists 24 packages and 29 chunks. Package kinds:

- `source` — one archive per dependency (GNU Mes, TinyCC, coreutils, bash,
  make, musl, binutils, glibc, gcc, and other userland).
- `binary` — Nix-built seed closures: static busybox, static bash, TinyCC,
  GNU make.
- `support` — chroot scripts (`/bootstrap/{bootstrap.sh,verify.sh,env.sh,README}`).

Each package entry has `plaintext` and `ciphertext` (sha256 and bytes), and an
ordered `chunks` list with `cid` and `url`.

The full chroot bundle is one encrypted archive:

```
https://ipfs-public.jmikedupont2.workers.dev/ipfs/bafkreihr5mkxpcmh3piub4g345wdkijve47dctlh6a7a43tpgqs4rznv24
```

The encrypted ISO is the other full bundle (section 1).

Publish a private package set to your own recipient:

```sh
SOPS_AGE_KEY_FILE=~/.config/sops/age/keys.txt \
AGE_RECIPIENT="<your age public key>" \
tools/publish-bootstrap-packages.sh
```

Use `AGE_RECIPIENT` to encrypt to a partner. Keep the private key off the
Worker and off git.

### 4.3 Fetch and decrypt one private package (partner side)

```sh
MANIFEST_URL="https://ipfs-public.jmikedupont2.workers.dev/ipfs/bafkreicrqgtb3xgklolulw55oi6rzmkeo3t2ahfganccnddwdup3reikf4"
curl -fsS "$MANIFEST_URL" -o packages.manifest.json

# Show the package names.
jq -r '.packages[] | "\(.kind)\t\(.name)\t\(.chunks|length) chunk(s)"' packages.manifest.json

# Select one package by name and download its chunks in order.
PKG="gcc-14.4.0.tar.xz"
jq -r --arg n "$PKG" '.packages[] | select(.name==$n) | .chunks[] | .url' \
  packages.manifest.json > urls.txt

: > "$PKG.age"
while read -r u; do curl -fsS "$u" >> "$PKG.age"; done < urls.txt
sha256sum "$PKG.age"
jq -r --arg n "$PKG" '.packages[] | select(.name==$n) | .ciphertext.sha256' \
  packages.manifest.json

age -d -i partner-age-key.txt "$PKG.age" > "$PKG"
jq -r --arg n "$PKG" '.packages[] | select(.name==$n) | .plaintext.sha256' \
  packages.manifest.json
sha256sum "$PKG"
```

For the full stack:

```sh
cat bootstrap-chunks/*.part-* > freebuff2-bootstrap.tar.zst.age
age -d -i partner-age-key.txt freebuff2-bootstrap.tar.zst.age \
  | zstd -dc | tar -xf - -C rootfs
chroot rootfs /bin/sh /bootstrap/bootstrap.sh all
chroot rootfs /bin/sh /bootstrap/verify.sh
```

Every payload is ciphertext on the Worker. The manifest is plaintext metadata.
Only the age private key opens the package.

See `docs/BOOTSTRAP.md` and `docs/ISO.md` for the build and roundtrip details.

## 5. Share in rooms: public and private, live or static

A Kant room is derived from a 32-byte secret: `room = witness(secret)`.
The room has two forms:

- **Live relay room** — chat and file shares go through the relay
  (`/relay/room/<room>`). Files are encrypted with a per-file key and posted
  as a `KZPUB1` line. The loader decrypts in the browser.
- **Static room** — one HTML page holds everything. You open it from the
  gateway CID. There is no relay and no chat. There are two privacy modes:
  public and private.

The invite link is a bearer secret. Do not print it in a paste, a commit, or
a log.

### 5.1 Live public room

Use the public relay on the Worker. Anyone with the invite can read and post.

Create a room and share the invite with `zos` (or use the loader page):

```sh
# Create/join a room from an invite link.
zos chat join 'https://ipfs-public.jmikedupont2.workers.dev/loader#<kzinvite-code>' \
  --as alice

# Read the room.
zos chat read --limit 20

# Post a line.
zos chat say "hello from the public room" --as alice
```

In a browser, open the invite link:

```
https://ipfs-public.jmikedupont2.workers.dev/loader#<kzinvite-code>
```

The page is chat-first. It shows the chat, a file list, and the room site
view. It polls `{relay}/room/{room}`.

### 5.2 Live private room

Use one of these:

- **Public relay + private secret**: the same Worker `/relay`, but the room
  secret is only in the invite fragment. Only people with the invite can
  derive the room id and read it.
- **Private relay**: point the invite at your own relay origin. For example,
  the Rust relay from `docs/DEPLOY_IPFS_GATEWAY_CF.md` section 9.3 listens on
  `127.0.0.1:8787` behind TLS. The reference private relay is
  `https://solana.solfunmeme.com/relay`.

The invite has this shape:

```
kzinvite:<relay>:<secret>:<peer>
```

Encoded in a link, the fields are hex-encoded and joined with `:`:

```
https://<loader-host>/loader#<hex("kzinvite")>:<hex(relay)>:<hex(secret)>:<hex(peer)>
```

To pin the relay when a client must not change it, omit the pool fields
(below) and give only this invite.

### 5.3 Optional relays: add to the invite or to a relay pool

The loader reads more than one relay. You can add relays in two ways:

1. **In the invite**: add extra colon fields after the peer. Each extra field
   is a hex-encoded relay URL:

   ```
   kzinvite:<relay>:<secret>:<peer>:<hex(relay-2)>:<hex(relay-3)>
   ```

2. **In the page URL**: add a `relays=` query parameter with a comma-separated
   list:

   ```
   https://<loader-host>/loader?relays=https://relay-a.example,https://relay-b.example#<kzinvite-code>
   ```

The loader keeps the first relay as the default and puts all relays in a
selector. A user can switch relay when one is slow or rate-limited. Dedupe is
automatic, and each relay must be `http://` or `https://`.

This is the relay pool: one room secret, many relay edges. The same room can
be carried on Cloudflare, a VPS, or a self-hosted relay.

### 5.4 Static room: public

A static room is one self-contained page on the gateway. The page has no
network call after load and no relay. You build it once and publish the HTML
as a file:

1. Put the public files (or links to their `/ipfs/<cid>` URLs) in the page.
2. Add the page to the Worker assets and manifest (section 3).
3. Share the CID URL:

```
https://ipfs-public.jmikedupont2.workers.dev/ipfs/<page-cid>
```

Anyone with the CID can open the page and read the files. This is the public
static room.

### 5.5 Static room: private

A private static room is the same page, but:

- The ciphertexts of the files are embedded in the page (base64).
- The decryption keys are in the URL fragment:
  `#kzstatic1:<base64url(JSON)>`.
- The page and the ciphertexts are public. The fragment never goes to a
  server. Only a person with the full link can decrypt.

The reference builder is `~/projects/fast/deploy/bin/week-review-release`
(see `~/DOCS/2026-12-21-week-review-plugins-static-invite.md`).
Its `invite` step runs these rules:

1. For each file: encrypt the plaintext with a fresh key (KZC1:
   XChaCha20-Poly1305), compute `plaintext_sha256` and `cipher_sha256`.
2. Embed the ciphertexts in the HTML as base64.
3. Put the key and digests in a JSON object, base64url-encode it, and set the
   fragment to `#kzstatic1:<payload>`.
4. Write the full link to a mode-0600 file. Do not commit it or paste it.
5. Publish only the HTML page CID.

The page checks the ciphertext SHA-256, decrypts, checks the plaintext
SHA-256, then offers a download button per file. A wrong key or changed byte
is refused.

An example from the week-review work is the public page CID
`bafkreifrqf7fhi437jfaq7s37xular5tajnw3onfpmezabbprk46c6mkmi`
(`week-review-invite.html`, 3,505,902 bytes). The link with the key was kept
private.

When to use each room form:

| Need | Room form |
| --- | --- |
| Public files, no chat, one link | Public static room |
| Private files, no chat, one link, no relay | Private static room |
| Public chat + live file shares | Live public room |
| Private chat + live file shares | Live private room (invite or private relay) |
| Serve chat across several relays | Live room with relay pool |

### 5.6 Optional plugins in a room

The loader can run a `.wasm` file that is shared in the room, with no server
code. The loader decodes the file from its `KZPUB1` record, decrypts it, and
then runs it in the browser:

- **ZOS plugin ABI**: the loader calls `zos_plugin_init` and
  `zos_plugin_invoke` for `detect`, `meta`, `content`, and `html`. Each
  result shows in the page. HTML answers open in a sandboxed iframe.
- **Data-accessor modules** (`html_ptr`, `meta_ptr`, `post_ptr`) are read.
- **Kant kernel modules** (`fnv_offset`, `fnv1a_step`, `u64_byte`, `hex_hi`,
  `hex_lo`) recompute the room witness to check the invite.
- **Anything else** runs and shows its output in the file row.

To add a plugin to a room:

1. Publish the plugin as a `.wasm` file. Encrypt it with the room file share
   and post the `KZPUB1` line (same flow as any private file share).
2. Open the invite link. On first open of the file row, the loader decrypts
   and runs the module.
3. The plaintext module never stays on a server. It is handled in the browser
   only.

A plugin is optional. A room works without one.

## 6. Checks and troubleshooting

| Problem | Fix |
| --- | --- |
| `404 {"error":"cid is not published here"}` | CID is not in `assets/manifest.json`, or you did not redeploy after adding it. |
| `500 {"error":"published but file missing in assets"}` | Manifest has the CID, but `assets/files/<cid>` is missing. |
| `405 method not allowed` | IPFS routes accept only GET/HEAD/OPTIONS. POST is for `/relay/room/...` only. |
| HTTP 429 on `*.workers.dev` | Edge rate limit for that host and client IP. Retry later or use a custom domain. |
| `/loader` calls an old host | Set `CF_BASE` in `assets/loader.js` to your Worker URL and redeploy. |
| Deploy fails on Durable Objects | The account or plan does not allow Durable Objects, or the migration tag conflicts. Remove the relay and DO blocks if you do not need rooms. |
| Invite opens but no chat | Check the relay in the invite with `/relay/health`. If it answers 500 quota, wait for reset or add a second relay in the pool. |
| `age: no identity matched` | The private key does not match the recipient in the manifest. Use the right key or re-encrypt to your recipient. |
| `sha256sum` mismatch on a chunk | The download is incomplete or changed. Download the chunk again from its `url` in the manifest. |
| Room chat is empty after a long pause | Rooms on the relay expire after 6 hours of silence. Republish the key shares. |

## 7. Reference

Live endpoints on the reference account:

| URL | What it is |
| --- | --- |
| `https://ipfs-public.jmikedupont2.workers.dev/` | Gateway CID list |
| `https://ipfs-public.jmikedupont2.workers.dev/ipfs/<cid>` | Published file |
| `https://ipfs-public.jmikedupont2.workers.dev/relay/health` | Relay health |
| `https://ipfs-public.jmikedupont2.workers.dev/loader` | Loader room page |
| `https://ipfs-public.jmikedupont2.workers.dev/chat` | WASM chat page |
| `https://freebuff2-ipfs-public.purple-fire-b881.workers.dev/artifacts.json` | Freebuff2 artifact registry |
| `https://freebuff2-ipfs-public.purple-fire-b881.workers.dev/selfhost` | Self-hosted board |
| `https://freebuff2-ipfs-public.purple-fire-b881.workers.dev/report` | Deployment report |
| `https://ipfs-public.pages.dev/` | Static deploy guide mirror |

Published CIDs used in this guide:

| Item | CID |
| --- | --- |
| ISO manifest | `bafkreifkncetecf7i2htuijpkwxg5nnq3jwmxymespdjen6zfo6vx4bqee` |
| Package index manifest | `bafkreicrqgtb3xgklolulw55oi6rzmkeo3t2ahfganccnddwdup3reikf4` |
| Full bootstrap bundle manifest | `bafkreihr5mkxpcmh3piub4g345wdkijve47dctlh6a7a43tpgqs4rznv24` |
| Source archive | `bafkreicmls2psfcgh2ic7kjkr7zeramnfl2ey3a2zffxxmi25j67bwhune` |
| Static invite example | `bafkreifrqf7fhi437jfaq7s37xular5tajnw3onfpmezabbprk46c6mkmi` |

Repo files:

| File | Purpose |
| --- | --- |
| `docs/ISO.md` | ISO layout, build, boot, and encrypted publish flow |
| `docs/BOOTSTRAP.md` | Bootstrap bundle and per-package publish flow |
| `docs/DEPLOY_IPFS_GATEWAY_CF.md` | Deploy the Worker on your own account, Rust relay, WASM chat, zos plugin |
| `docs/DEPLOYMENTS.md` | Measured deployment inventory |
| `docs/SERVERS.md` | Server inventory and add-a-server checklist |
| `docs/PASTE_TILE_PUBLISH.md` | Publish a paste as a tile |
| `tools/publish-iso.sh` | Build, encrypt, publish the ISO |
| `tools/publish-bootstrap.sh` | Build, encrypt, publish the full bundle |
| `tools/publish-bootstrap-packages.sh` | Build, encrypt, publish per-package set |
| `tools/publish-public.sh` | Publish source archive and crate |
| `tools/stage-cloudflare.sh` | Stage Worker assets |
| `cloudflare/worker.js`, `cloudflare/relay.js`, `cloudflare/store.js` | Worker, relay, room store |
| `cloudflare/wrangler.toml` | Worker name, Durable Object binding, assets |
| `assets/selfhost.html`, `assets/selfhost.js` | Self-hosted board |
| `assets/chat.html`, `assets/chat.js` | WASM chat client |

Related docs in `~/DOCS`:

- `2026-12-19-ipfs-loader-private-channel.md` — loader, invite, `KZPUB1`,
  relay peering, chat bot.
- `2026-12-20-publish-cloudflare-room-share.md` — public and private file
  publish, `KZPUB1` share.
- `2026-12-21-week-review-plugins-static-invite.md` — static invite
  (`kzstatic1`) page and plugin release.
- `2026-12-20-sm-cf-ipfs-nora-pipeline.md` — Nix → Nora → IPFS → Cloudflare
  pipeline.
