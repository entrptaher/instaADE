#!/bin/bash
# Run on an operator machine. Only the keys and invite pass through it.
set -euo pipefail
if [[ $# != 2 || "$1" = "$2" || ! "$1" =~ ^[A-Za-z0-9_][A-Za-z0-9_.-]*$ || ! "$2" =~ ^[A-Za-z0-9_][A-Za-z0-9_.-]*$ ]]; then
    echo 'Usage: ./deploy.sh HOST_SSH_ALIAS PEER_SSH_ALIAS' >&2
    exit 2
fi
cd "$(dirname "$0")"
umask 077
remote() {
    ssh -T -o BatchMode=yes -o ConnectTimeout=20 "$@"
}
for box in "$1" "$2"; do
    remote "$box" 'set -eu; mountpoint -q /insta_volume; test -c /dev/fuse
        test ! -e "$HOME/.local/share/meshfs/config.json" || {
            echo "Legacy installation found. Use upgrade.sh instead." >&2; exit 1; }
        test ! -e "$HOME/.local/share/nestspanfs/config.json" || {
            echo "Already configured. Use nestspanfs status or start." >&2; exit 1; }
        test ! -e "$HOME/shared" || {
            echo "Move the existing shared directory before deploying." >&2; exit 1; }'
done
for box in "$1" "$2"; do
    COPYFILE_DISABLE=1 tar -cf - nestspanfs install.sh bench.py api/*.mjs api/client.py api/package*.json | remote "$box" '
        set -eu; umask 077
        mkdir -p "$HOME/.local/share/nestspanfs/src"
        cd "$HOME/.local/share/nestspanfs/src"
        tar -xf -
        bash ./install.sh'
done
remote "$1" '~/.local/bin/nestspanfs init'
remote "$2" '~/.local/bin/nestspanfs key' |
    remote "$1" '~/.local/bin/nestspanfs invite' |
    remote "$2" '~/.local/bin/nestspanfs join'
echo "Check both hosts with ~/.local/bin/nestspanfs status"
