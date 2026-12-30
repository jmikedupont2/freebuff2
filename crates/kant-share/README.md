# kant-share

Reusable Rust helper for plugins that need to capture data and share it in a
private Kant chat room.

It reuses the `ipfs-core` invite/room/chat protocol and keeps the same wire
formats as `kant-chat` and the browser loader:

- Invite: `kzinvite:<relay>:<secret>:<peer>` in the URL fragment.
- Room: `witness(secret)`.
- Chat line: witnessed `kzchat` envelope.
- Encrypted blob: `KZC1 || nonce(24) || ciphertext || tag(16)` with
  XChaCha20-Poly1305 and a fresh 32-byte key.
- Share record: a `KZPUB1 <json>` chat line with `cid`, `url`, `key`, `name`,
  `mime`, `size`, `sha256`, `cipher_sha256`.

Only ciphertext is published as a raw CIDv1 in the IPFS Worker assets. The
per-file key goes only to the private room as a witnessed chat line. People
with the invite link open the loader and decrypt in the browser.

## Use from a plugin

Add the crate as a native-only dependency and call:

- `ShareConfig::from_json(input)` to read common fields (`state`, `relay`,
  `loader`, `peer`, `cf_root`, `cf_url`, `ipfs_url`, `dry_run`, `new_room`,
  `deploy`, `key`, `nonce`).
- `share_payload(&cfg, bytes, name, mime)` to encrypt, publish, create the
  room if needed, and post the `KZPUB1` message. It returns the invite link and
  share metadata.
- `join_invite`, `read_room`, `fetch_payload`, and `invite_link` for the room
  session and decrypt side.

Defaults match the existing `ipfs-public` Worker and loader:
`https://ipfs-public.jmikedupont2.workers.dev`. Override with environment
variables (`ZOS_SHARE_RELAY`, `ZOS_SHARE_LOADER`, `IPFS_PUBLIC_ROOT`,
`IPFS_PUBLIC_BASE`, `KANT_SOPS_REGISTRY`, `IPFS_URL`) or JSON fields.

Native publishing writes the ciphertext into `cf_root` (default
`/mnt/data3/kant/ipfs-public`) and runs `wrangler deploy` with SOPS or
environment Cloudflare credentials. If `ipfs_url` is set (for example
`http://127.0.0.1:8094`), it also calls `POST /api/ipfs/add` and checks the
returned CID. Use `dry_run: true` for offline checks and `deploy: false` to
stage without deploying.
