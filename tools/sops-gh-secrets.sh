#!/usr/bin/env bash
# sops-gh-secrets.sh — read the sops registry and set GitHub Actions secrets.
# Values never print. Use GH_REPO or --repo owner/name; default is the git origin.
#
#   tools/sops-gh-secrets.sh [--repo owner/name] [--dry-run]
#
# Env: KANT_SOPS_REGISTRY (default /mnt/data1/kant/pastebin/.sops/registry.sops.yaml)
#      SOPS_AGE_KEY_FILE (default ~/.config/sops/age/keys.txt)
#      NORA_TOKEN, IA_ACCESS_KEY, IA_SECRET_KEY (optional extra values)
set -euo pipefail

REPO=${GH_REPO:-}
DRY=0
while [ $# -gt 0 ]; do
  case "$1" in
    --repo) REPO=$2; shift 2 ;;
    --dry-run) DRY=1; shift ;;
    *) echo "usage: $0 [--repo owner/name] [--dry-run]" >&2; exit 2 ;;
  esac
done

ROOT=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
cd "$ROOT"
if [ -z "$REPO" ]; then
  REPO=$(git remote get-url origin 2>/dev/null | sed -E 's#(git@github.com:|https://github.com/)##; s#\.git$##')
fi
[ -n "$REPO" ] || { echo "sops-gh-secrets: no GitHub repo (use --repo or GH_REPO)" >&2; exit 1; }

REG=${KANT_SOPS_REGISTRY:-/mnt/data1/kant/pastebin/.sops/registry.sops.yaml}
AGE=${SOPS_AGE_KEY_FILE:-$HOME/.config/sops/age/keys.txt}
[ -f "$REG" ] || { echo "sops-gh-secrets: missing registry $REG" >&2; exit 1; }
command -v sops >/dev/null || { echo "sops-gh-secrets: sops not on PATH" >&2; exit 1; }
[ "$DRY" -eq 1 ] || command -v gh >/dev/null || { echo "sops-gh-secrets: gh not on PATH" >&2; exit 1; }

export SOPS_AGE_KEY_FILE="$AGE"
tmp=$(mktemp)
trap 'rm -f "$tmp"' EXIT
sops -d --output-type json "$REG" > "$tmp"

get_json() { python3 - "$tmp" "$1" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
cur = d
for part in sys.argv[2].split('.'):
    if not isinstance(cur, dict):
        cur = None
        break
    cur = cur.get(part)
print(cur if isinstance(cur, str) else "")
PY
}

set_secret() {
  local name=$1 value=$2
  if [ -z "$value" ]; then
    echo "skip $name (no source value)"
    return 0
  fi
  if [ "$DRY" -eq 1 ]; then
    echo "would set $name on $REPO (len=${#value})"
  else
    gh secret set "$name" --repo "$REPO" --body "$value"
    echo "set $name on $REPO (len=${#value})"
  fi
}

CF_ACCOUNT_ID=$(get_json cloudflare.account_id)
CF_API_TOKEN=$(get_json cloudflare.api_token)
IPFS_WRITE_TOKEN=$(get_json IPFS_WRITE_TOKEN)

# Workflow names
set_secret CLOUDFLARE_ACCOUNT_ID "$CF_ACCOUNT_ID"
set_secret CLOUDFLARE_API_TOKEN "$CF_API_TOKEN"
set_secret CLOUDFLARE_PAGES_API_TOKEN "$CF_API_TOKEN"
set_secret IPFS_WRITE_TOKEN "$IPFS_WRITE_TOKEN"

# Legacy aliases used by some scripts/workflows.
set_secret CF_ACCOUNT_ID "$CF_ACCOUNT_ID"
set_secret CF_API_TOKEN "$CF_API_TOKEN"

# Optional secrets not in the current registry; supply them from env.
set_secret NORA_TOKEN "${NORA_TOKEN:-}"
set_secret IA_ACCESS_KEY "${IA_ACCESS_KEY:-}"
set_secret IA_SECRET_KEY "${IA_SECRET_KEY:-}"

# If local archive.org credentials exist, use them when env is not set.
IA_INI="$HOME/.config/internetarchive/ia.ini"
if [ -f "$IA_INI" ] && { [ -z "${IA_ACCESS_KEY:-}" ] || [ -z "${IA_SECRET_KEY:-}" ]; }; then
  ack=$(awk -F' *= *' 'tolower($1)=="s3_access_key" || tolower($1)=="access_key" {print $2; exit}' "$IA_INI" | tr -d '\r')
  sec=$(awk -F' *= *' 'tolower($1)=="s3_secret_key" || tolower($1)=="secret_key" {print $2; exit}' "$IA_INI" | tr -d '\r')
  [ -n "${IA_ACCESS_KEY:-}" ] || set_secret IA_ACCESS_KEY "$ack"
  [ -n "${IA_SECRET_KEY:-}" ] || set_secret IA_SECRET_KEY "$sec"
fi

if [ "$DRY" -eq 0 ]; then
  echo "== secrets on $REPO =="
  gh secret list --repo "$REPO"
fi
