# Repository manager

The freebuff2 repository manager is available from four places that share one
implementation (`crates/zos-repo-manager/src/repo_manager.rs`):

| Surface | Location |
|---|---|
| Self-hosted board | `ipfs-public serve` → `/selfhost` → **Repos** tab, backed by `/api/repos/*` |
| ZOS FFI plugin | `crates/zos-repo-manager` → `libzos_repo_manager.so`, manifest `deploy/zos-repo-manager.manifest.json` |
| Nora crate | `zos-repo-manager` (`cargo add zos-repo-manager --registry nora`) |
| Public landing page | `/repo-manager` on the Worker and the static Pages site (`assets/repo-manager.html`) |

## Local board

```bash
cargo build --release --bin ipfs-public
./target/release/ipfs-public serve \
  --assets-dir cloudflare/assets \
  --repos-dir ~/projects
# open http://127.0.0.1:8788/selfhost and choose Repos
```

`--repos-dir` is repeatable. Without it the server searches the current
directory (and its parent when run inside a git repository). `--worktrees-dir`
overrides where new worktrees are created; the default is
`freebuff2-worktrees` beside the first repository/search directory.

The Repos tab lists repositories with branch/HEAD, dirty paths, working-tree
and `.git` sizes, branches, remote branches, stashes, and worktrees. It can:

- run `git fetch --all --prune`;
- create, switch, and safely delete local branches, including **Stash + switch**
  for dirty trees;
- push, pop, apply, or drop stashes;
- scan untracked/ignored files with glob patterns (`*`, `?`, `**`; a pattern
  without `/` matches a basename) and a minimum size, then prune only matching
  ignored files after confirmation — tracked files are never deleted;
- add worktrees on existing or new branches, remove clean worktrees, and prune
  stale worktree metadata.

`/api/repos/*` is available only in `serve` mode. Mutating requests must be
same-origin; keep the default `127.0.0.1` bind unless remote access is intended.

## ZOS plugin

```bash
cargo build --release --locked --manifest-path crates/zos-repo-manager/Cargo.toml
cargo test --locked --manifest-path crates/zos-repo-manager/Cargo.toml
```

The plugin exports the standard `zos_plugin_name`, `zos_plugin_version`,
`zos_plugin_description`, `zos_plugin_init`, `zos_plugin_destroy`,
`zos_plugin_free_string`, and `zos_plugin_invoke` ABI.

```bash
# cwd and its parent are searched by default
zos invoke zos-repo-manager list '{}'

# or point at explicit roots / worktrees dir
zos invoke zos-repo-manager list '{"repos_dirs":["/home/me/projects"]}'

zos invoke zos-repo-manager scan \
  '{"repos_dirs":["/home/me/projects"],"repo":"myrepo","patterns":["target/**","publish/work/**"],"min_bytes":10485760}'

zos invoke zos-repo-manager branches \
  '{"repos_dirs":["/home/me/projects"],"repo":"myrepo","action":"switch","branch":"main","stash":true}'

zos invoke zos-repo-manager prune \
  '{"repos_dirs":["/home/me/projects"],"repo":"myrepo","patterns":["target/**"],"min_bytes":10485760,"confirm":true}'

zos invoke zos-repo-manager worktrees \
  '{"repos_dirs":["/home/me/projects"],"repo":"myrepo","action":"add","name":"feature-x","branch":"feature/x"}'
```

Operations: `status`, `about`, `tile`, `list`, `fetch`, `branches`, `stash`,
`scan`, `prune`, `worktrees`. Plugin config JSON accepts `repos_dir` /
`repos_dirs`, `worktrees_dir`, `default_repo`, `patterns`, and `min_bytes`;
per-call input can override them. If `repo` is omitted, `default_repo` is used
or the sole discovered repository is selected.

## Nora package

The `zos-repo-manager` crate is publishable to the Nora registry:

```bash
cargo add zos-repo-manager --registry nora
```

Build/package a local `.crate` (and `publish/zos-repo-manager-latest.json`):

```bash
./tools/publish-repo-manager.sh
```

Publish to Nora when the version is not already indexed:

```bash
./tools/publish-repo-manager.sh --publish
```

`NORA_URL` (default `http://127.0.0.1:4000`), `NORA_PUBLIC_URL`, `NORA_INDEX`,
and `NORA_TOKEN` (exported to Cargo as `CARGO_REGISTRIES_NORA_TOKEN`) can be
overridden in the environment. The script is idempotent: an already indexed
version is skipped.

## Pipelight

`pipelight.toml` defines two pipelines:

```bash
pipelight run repo-manager          # test, build, package, build landing page
pipelight run repo-manager-publish  # package and publish to Nora
```

## GitHub Actions and Cloudflare Pages

`.github/workflows/repo-manager.yml`:

- tests `ipfs-public` and `zos-repo-manager`;
- builds the native binary and plugin `.so`;
- packages the Nora crate and builds `publish/work/repo-manager-pages-site`;
- uploads `freebuff2-repo-manager` artifacts;
- publishes to Nora when the `NORA_TOKEN` secret is configured;
- deploys the landing page to Cloudflare Pages on `main` when
  `CLOUDFLARE_PAGES_API_TOKEN` is configured. `CLOUDFLARE_REPO_MANAGER_PAGES_PROJECT`
  defaults to `freebuff2-repo-manager` (account override:
  `CLOUDFLARE_PAGES_ACCOUNT_ID`; falls back to `CLOUDFLARE_ACCOUNT_ID`).

The main `.github/workflows/cloudflare.yml` workflow also builds the plugin,
includes it in the artifact registry/Nix expressions, and serves
`assets/repo-manager.html` at Worker `/repo-manager` and in the shared Pages
site.
