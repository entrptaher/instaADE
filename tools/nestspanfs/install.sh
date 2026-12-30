#!/bin/bash
# Debian 13 amd64. Install to this user's home, never replace system CLIs.
set -euo pipefail
umask 077
test "$(uname -sm)" = 'Linux x86_64'
test -c /dev/fuse
mountpoint -q /insta_volume
systemctl --user show-environment >/dev/null
base="$HOME/.local/share/nestspanfs"
if [[ -e "$base/use-v1-layout" || -e "$HOME/.local/share/meshfs/config.json" ]]; then
    echo "Existing v1 installation. Use upgrade.sh to update its CLI." >&2
    exit 1
fi
mkdir -p "$HOME/.local/bin" "$base/bin"
dest="$HOME/.local/bin/nestspanfs"
if [[ -e "$dest" ]] && ! grep -q '^# NestspanFS client' "$dest"; then
    echo "Another nestspanfs executable exists. Leaving it in place." >&2
    exit 1
fi
if ! command -v fusermount3 >/dev/null; then
    sudo -n apt-get install -y --no-install-recommends fuse3
fi
source_dir=$(cd "$(dirname "$0")" && pwd)
node -e 'require("node:sqlite")'
command -v npm >/dev/null
mkdir -p "$base/src/api"
for file in "$source_dir"/api/{*.mjs,client.py,package*.json}; do
    if [[ ! "$file" -ef "$base/src/api/${file##*/}" ]]; then
        install -m600 "$file" "$base/src/api/"
    fi
done
npm ci --prefix "$base/src/api" --omit=dev --ignore-scripts --no-audit --no-fund
tmp=$(mktemp -d "$base/install.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
cd "$tmp"
fetch() {
    local name=$1 url=$2 hash=$3
    curl --retry 3 --max-time 180 -fsSL "$url" -o "$name.tgz"
    echo "$hash  $name.tgz" | sha256sum -c -
    tar -xzf "$name.tgz" "$name"
    install -m 700 "$name" "$base/bin/$name.new"
    mv "$base/bin/$name.new" "$base/bin/$name"
}
fetch juicefs https://github.com/juicedata/juicefs/releases/download/v1.4.2/juicefs-1.4.2-linux-amd64.tar.gz \
    79648a0a67145bf42ca4e8336578c13a5bbc9a0bd34df340b3b93dac1e975247
fetch tailcat https://github.com/tailscale/tailcat/releases/download/v0.8.0/tailcat_0.8.0_linux_amd64.tar.gz \
    46a243659c28249f42702ecad4af136a388d5c8f7a77a7eaaa77f98495d5ba61
# Extract Debian packages without starting a global database.
apt-get download rclone valkey-server valkey-tools libjemalloc2 liblzf1
for deb in ./*.deb; do dpkg-deb -x "$deb" "$base/packages"; done
export LD_LIBRARY_PATH="$base/packages/usr/lib/x86_64-linux-gnu"
"$base/packages/usr/bin/valkey-server" --version
"$base/packages/usr/bin/rclone" version
"$base/bin/juicefs" version
install -m 700 "$source_dir/nestspanfs" "$dest.new"
mv "$dest.new" "$dest"
echo 'Installed nestspanfs. Run nestspanfs --help for pairing.'
