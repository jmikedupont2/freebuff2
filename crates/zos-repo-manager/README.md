# zos-repo-manager

ZOS FFI plugin and shared local git repository manager core for freebuff2.

It backs the **Repos** tab in `ipfs-public serve` and exposes the same actions
through the `zos_plugin_*` ABI:

- `list` — repositories under configured roots, branch/HEAD, dirty paths,
  working-tree and `.git` sizes, branches, remote branches, stashes, worktrees.
- `fetch` — `git fetch --all --prune`.
- `branches` — `switch` (optional `stash: true`), `create`, `delete` (safe `-d`).
- `stash` — `push`, `pop`, `apply`, `drop`.
- `scan` / `prune` — find and delete only untracked/ignored large files matching
  glob patterns (`*`, `?`, `**`); tracked files are never deleted. `prune`
  requires `confirm: true`.
- `worktrees` — `add`, `remove`, `prune`.
- `about` / `status` / `tile` — plugin metadata.

## Build

```bash
cargo build --release --locked --manifest-path crates/zos-repo-manager/Cargo.toml
cargo test --locked --manifest-path crates/zos-repo-manager/Cargo.toml
```

Artifact: `crates/zos-repo-manager/target/release/libzos_repo_manager.so`
Manifest: `deploy/zos-repo-manager.manifest.json`

## ZOS invoke examples

```bash
zos invoke zos-repo-manager list '{"repos_dirs":["/home/me/projects"]}'
zos invoke zos-repo-manager scan '{"repos_dirs":["/home/me/projects"],"repo":"myrepo","patterns":["target/**","publish/work/**"],"min_bytes":10485760}'
zos invoke zos-repo-manager worktrees '{"repos_dirs":["/home/me/projects"],"repo":"myrepo","action":"add","name":"feature-x","branch":"feature/x"}'
```

Config JSON accepts `repos_dir` / `repos_dirs`, `worktrees_dir`,
`default_repo`, `patterns`, and `min_bytes`; per-call input can override them.
With no config it searches the current directory (and parent when inside a
repo), and creates worktrees under `freebuff2-worktrees` beside the repo/search
directory.

## Nora package

```bash
cargo add zos-repo-manager --registry nora
# or publish from a checkout:
./tools/publish-repo-manager.sh           # build package record
./tools/publish-repo-manager.sh --publish # publish to Nora if version is new
```

## Pipelight

From the repository root:

```bash
pipelight run repo-manager          # test, build, package, build page
pipelight run repo-manager-publish  # publish crate to Nora
```

## Local board

```bash
cargo build --release --bin ipfs-public
target/release/ipfs-public serve --assets-dir cloudflare/assets --repos-dir ~/projects
# open http://127.0.0.1:8788/selfhost and choose Repos
```
