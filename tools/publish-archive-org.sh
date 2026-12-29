#!/usr/bin/env bash
# publish-archive-org.sh — upload a file to archive.org with the S3 API.
#
#   tools/publish-archive-org.sh FILE [ITEM]
#
# Env: IA_ACCESS_KEY, IA_SECRET_KEY (required)
#      IA_ITEM (default: freebuff2-distribution)
#      IA_TITLE (default: freebuff2 distribution disk)
set -euo pipefail

FILE=${1:?usage: publish-archive-org.sh FILE [ITEM]}
ITEM=${2:-${IA_ITEM:-freebuff2-distribution}}
: "${IA_ACCESS_KEY:?IA_ACCESS_KEY is required}"
: "${IA_SECRET_KEY:?IA_SECRET_KEY is required}"
[ -f "$FILE" ] || { echo "publish-archive-org: missing file $FILE" >&2; exit 1; }

BASE=$(basename "$FILE")
ENCODED=$(python3 -c 'import sys, urllib.parse; print(urllib.parse.quote(sys.argv[1]))' "$BASE")
URL="https://s3.us.archive.org/${ITEM}/${ENCODED}"
SHA=$(sha256sum "$FILE" | cut -d' ' -f1)
BYTES=$(stat -c %s "$FILE")

echo "== archive.org upload: $ITEM/$BASE ($BYTES bytes, sha256 $SHA)"
http=$(curl -sS -o /tmp/ia-upload-response.txt -w '%{http_code}' \
  -X PUT --upload-file "$FILE" \
  -H "Authorization: LOW ${IA_ACCESS_KEY}:${IA_SECRET_KEY}" \
  -H "x-archive-auto-make-bucket: 1" \
  -H "x-archive-meta-title: ${IA_TITLE:-freebuff2 distribution disk}" \
  -H "x-archive-meta-mediatype: software" \
  -H "x-archive-meta-description: freebuff2 Nix-built Rust/WASM distribution ISO, sha256 ${SHA}" \
  -H "x-archive-meta-sha256: ${SHA}" \
  "$URL")

if [ "$http" != "200" ] && [ "$http" != "201" ] && [ "$http" != "204" ]; then
  echo "publish-archive-org: HTTP $http" >&2
  cat /tmp/ia-upload-response.txt >&2 || true
  exit 1
fi

echo "https://archive.org/details/${ITEM}"
echo "https://archive.org/download/${ITEM}/${BASE}"
