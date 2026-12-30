#!/bin/bash
# Deploy an independent cloud workspace with a separate owner key.
set -euo pipefail
umask 077
cd "$(dirname "$0")"
flags=()
if [[ ${1:-} == --dry-run ]];then
    flags+=(--dry-run)
    shift
fi
if [[ $# != 1 || "$1" != /* ]];then
    echo "Usage: $0 [--dry-run] ABSOLUTE_OWNER_KEY_PATH" >&2
    exit 2
fi
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
node --input-type=module - "$1" "$tmp" <<'JS'
import fs from "node:fs";
import {randomBytes} from "node:crypto";
const keyPath=process.argv[2];
if(!fs.existsSync(keyPath)){
  fs.writeFileSync(keyPath,randomBytes(32).toString("hex"),{flag:"wx",mode:0o600});
}
const stat=fs.lstatSync(keyPath);
if(!stat.isFile() || (stat.mode & 0o077)) throw Error("Expected a private regular file");
const key=fs.readFileSync(keyPath,"utf8").trim();
if(!/^[a-f0-9]{64}$/.test(key))throw Error("Invalid key format");
fs.writeFileSync(process.argv[3]+"/keys.json",JSON.stringify({OWNER_KEY:key}),{mode:0o600});
JS
WRANGLER_SEND_METRICS=false "${WRANGLER:-wrangler}" deploy "${flags[@]}" --secrets-file "$tmp/keys.json"
