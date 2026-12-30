#!/bin/bash
# In-place upgrade for this prototype only. Keep live processes and state intact.
set -euo pipefail
umask 077
cd "$(dirname "$0")"
bin="$HOME/.local/bin"
old="$HOME/.local/share/meshfs"
new="$HOME/.local/share/nestspanfs"
unit="$HOME/.config/systemd/user/meshfs@.service"
launcher="$bin/nestspanfs"
fail() { echo "$1" >&2; exit 1; }

[[ -f "$old/config.json" && -f "$unit" && ! -L "$unit" ]] || fail "Missing original installation"
[[ ! -L "$new" && ! -e "$new/config.json" ]] || fail "Conflicting installation"
[[ ! -e "$launcher" && ! -L "$launcher" ]] || {
    [[ -f "$new/use-v1-layout" && ! -L "$launcher" ]] && grep -q '^# NestspanFS client' "$launcher" ||
        fail "Another nestspanfs executable exists"
}
if [[ ! -f "$new/use-v1-layout" ]]; then
    [[ ! -L "$bin/meshfs" && -f "$bin/meshfs" ]] || fail "Unrecognized CLI"
    grep -q '^# MeshFS client for Debian Linux' "$bin/meshfs" || fail "Unrecognized CLI"
    grep -Fxq 'ExecStart=%h/.local/bin/meshfs service %i' "$unit" || fail "Unrecognized service"
    grep -Fxq 'WorkingDirectory=%h/.local/share/meshfs' "$unit" || fail "Unrecognized service state"
fi
mkdir -p "$new/src" "$new/rollback"
if [[ ! -f "$new/use-v1-layout" ]]; then
    cp -p "$unit" "$new/rollback/original.service"
    cp -p "$bin/meshfs" "$new/rollback/original-cli"
    touch "$new/use-v1-layout"
fi
for file in nestspanfs bench.py install.sh upgrade.sh; do
    if [[ ! "$file" -ef "$new/src/$file" ]]; then
        install -m 700 "$file" "$new/src/$file"
    fi
done
install -m 700 nestspanfs "$launcher.new"
mv "$launcher.new" "$launcher"
"$launcher" status
if grep -Fxq 'ExecStart=%h/.local/bin/meshfs service %i' "$unit"; then
    sed -e 's|^ExecStart=%h/.local/bin/meshfs |ExecStart=%h/.local/bin/nestspanfs |' \
        -e 's/^Description=MeshFS /Description=NestspanFS /' "$unit" > "$unit.new"
    mv "$unit.new" "$unit"
fi
grep -Fxq 'ExecStart=%h/.local/bin/nestspanfs service %i' "$unit" || fail "Unexpected launcher"
systemctl --user daemon-reload
if [[ -f "$bin/meshfs" && ! -L "$bin/meshfs" ]] && cmp -s "$bin/meshfs" "$new/rollback/original-cli"; then
    mv "$bin/meshfs" "$new/rollback/previous-cli"
fi
echo "NestspanFS ready. No services restarted."
