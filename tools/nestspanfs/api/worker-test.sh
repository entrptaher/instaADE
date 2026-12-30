#!/bin/bash
# Explicitly use local workerd and a fresh store. Never run destructive tests against a deployed workspace.
set -euo pipefail
cd "$(dirname "$0")"
umask 077
tmp=$(mktemp -d)
port=18437
trap 'if [[ -n "${pid:-}" ]];then kill "$pid" 2>/dev/null || true;wait "$pid" 2>/dev/null || true; fi; rm -rf -- "$tmp"' EXIT
export WRANGLER_SEND_METRICS=false
export OWNER_KEY=$(node -p 'require("node:crypto").randomBytes(32).toString("hex")')
printf 'OWNER_KEY=%s\n' "$OWNER_KEY" > "$tmp/.dev.vars"
cp worker.mjs routes.mjs store.mjs wrangler.jsonc "$tmp/"
export TEST_WORKER="http://127.0.0.1:$port"
wrangler=${WRANGLER:-$(command -v wrangler)}
(cd "$tmp";exec "$wrangler" dev --local --ip 127.0.0.1 --port "$port" --inspector-port 18438) >"$tmp/log" 2>&1 &
pid=$!
for n in {1..45};do
    kill -0 "$pid" || exit 1
    if curl -s -o /dev/null "$TEST_WORKER/usage";then break;fi
    sleep 1
done
node --test test.mjs
