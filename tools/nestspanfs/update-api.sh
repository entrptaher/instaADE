#!/bin/bash
set -euo pipefail
umask 077
cd "$(dirname "$0")"
base="$HOME/.local/share/nestspanfs"
dest="$base/src/api"
bin="$HOME/.local/bin/nestspanfs"
grep -q '^# NestspanFS client' "$bin"
node -e 'require("node:sqlite")'
mountpoint -q "$HOME/shared"
if [[ ! -e "$dest/server.mjs" ]] && ss -H -ltn 'sport = :27346' | grep -q .;then
    echo 'API port 27346 is in use' >&2
    exit 1
fi
mkdir -p "$dest"
for file in api/*.mjs api/client.py api/package*.json; do
    if [[ ! "$file" -ef "$dest/${file##*/}" ]]; then install -m600 "$file" "$dest/";fi
done
npm ci --prefix "$dest" --omit=dev --ignore-scripts --no-audit --no-fund
if [[ ! nestspanfs -ef "$base/src/nestspanfs" ]];then install -m700 nestspanfs "$base/src/nestspanfs";fi
install -m700 nestspanfs "$bin.new"
mv "$bin.new" "$bin"
"$bin" enable-api
