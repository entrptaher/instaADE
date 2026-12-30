#!/bin/bash
# Collect both writers' observations without putting the operator in the data path.
set -euo pipefail
if [[ $# != 3 || "$1" = "$2" || ! "$1" =~ ^[A-Za-z0-9_][A-Za-z0-9_.-]*$ || ! "$2" =~ ^[A-Za-z0-9_][A-Za-z0-9_.-]*$ ]]; then
    echo 'Usage: ./compare.sh HOST_SSH_ALIAS PEER_SSH_ALIAS NEW_RESULTS_DIR' >&2
    exit 2
fi
umask 077
mkdir -- "$3"
run=$(python3 -c 'import secrets; print("trial-"+secrets.token_hex(6))')
options=(-T -o BatchMode=yes -o ConnectTimeout=20)
if [[ -n "${SSH_CONFIG:-}" ]]; then options+=(-F "$SSH_CONFIG"); fi
trial() {
    ssh "${options[@]}" "$1" "cd ~/.local/share/nestspanfs/src && python3 bench.py $run --output $run.jsonl >&2 && cat $run.jsonl" > "$3/$2.jsonl"
}
trial "$1" a "$3" & a=$!
trial "$2" b "$3" & b=$!
rc=0
wait "$a" || rc=1
wait "$b" || rc=1
if ((rc)); then echo "Incomplete run. Discard the partial files." >&2; exit 1; fi
python3 "$(dirname "$0")/results.py" "$3/a.jsonl" "$3/b.jsonl"
