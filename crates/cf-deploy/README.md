# cf-deploy

Rust Cloudflare deployer for the freebuff2 Worker (`cloudflare/worker.js` +
`cloudflare/assets/`). It replaces `npx wrangler` with the Cloudflare v4 REST
API, using the same endpoint paths, asset manifest hash, upload metadata and
multipart upload shapes as the revived Rust `wrangler-legacy` fork
(`~/projects/fast/wrangler-legacy`).

The library (`cf_deploy`) is pure Rust and builds for the host and for
`wasm32-unknown-unknown`. The CLI binary (`cf-deploy`) runs natively; CI builds
both outputs and deploys with the native binary.

## Commands

```bash
cd crates/cf-deploy
cargo build --release --locked --features cli --offline
./target/release/cf-deploy selftest
./target/release/cf-deploy manifest ../../cloudflare/assets
./target/release/cf-deploy list-workers
./target/release/cf-deploy deploy --config ../../cloudflare/wrangler.toml --dry-run
./target/release/cf-deploy deploy --config ../../cloudflare/wrangler.toml
```

wasm build:

```bash
CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_LINKER=wasm-ld \
  cargo build --release --locked --lib --target wasm32-unknown-unknown
# output: target/wasm32-unknown-unknown/release/cf_deploy.wasm
```

## Credentials

`CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID` from the environment. When
not set locally, the binary decrypts `cloudflare.api_token` and
`cloudflare.account_id` from
`/mnt/data1/kant/pastebin/.sops/registry.sops.yaml`. The token is sent to curl
on stdin (`--config -`), never on argv, stdout or stderr.

## Deploy

Reads `wrangler.toml`: `name`, `main`, `compatibility_date`,
`[[durable_objects.bindings]]`, `[assets]` (`directory`, `binding`),
`[[migrations]]`, and `[vars]`.

1. Uploads static assets with a Cloudflare Assets Upload Session: manifest
   hash = first 16 bytes of `SHA-256(bytes + extension)`, bucket parts are
   base64 with the file MIME type, then reads the completion JWT.
2. Uploads the module Worker: `metadata` part (main module, bindings, current
   migration step, vars, assets JWT) and one part per JS/wasm module in the
   main module directory.
3. Skips the migration when the Worker's current `migration_tag` already
   matches the last tag in `wrangler.toml`.

## GitHub Actions API

The same binary also drives a GitHub Actions workflow through the GitHub REST
API (`api.github.com`), combining the GitHub dispatch/poll calls with the
Cloudflare verification call. GitHub token: `GITHUB_TOKEN` or `GH_TOKEN`, else
`gh auth token`. Repo: `--repo owner/repo`, else the `git` origin remote.

```bash
./target/release/cf-deploy gh-dispatch --repo jmikedupont2/freebuff2 \
  --workflow cloudflare.yml --ref main
./target/release/cf-deploy deploy-github \
  --config ../../cloudflare/wrangler.toml --workflow cloudflare.yml --ref main
```

`deploy-github` snapshots existing workflow runs, dispatches
`workflow_dispatch` for the workflow on the ref, waits for the new run, polls
it until completion, then verifies the Worker exists through the Cloudflare
API (`list-workers`) unless `--no-verify` is set. It exits non-zero when the run
fails or times out.

## Nix

The root flake exposes `.#cf-deploy` and `.#cf-deploy-wasm`.
