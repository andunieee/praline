#!/usr/bin/env bash
# Build the release desktop app and lay it out for the Linux packages, in dist/stage:
#   portable/praline  the portable folder: bin/praline
#   root              what the .deb and .rpm install: that folder as /opt/praline, praline in /usr/bin, the menu
#                     entry, icons and AppStream metadata in /usr/share
# Usage: packaging/linux/stage.sh
set -euo pipefail
cd "$(dirname "$0")/../.."
version=$(bash packaging/version.sh)
cargo build --release --locked --features real-money --bin praline
target=$(cargo metadata --format-version 1 --no-deps | python3 -c 'import sys,json; print(json.load(sys.stdin)["target_directory"])')

stage=dist/stage
rm -rf "$stage"
portable=$stage/portable/praline
install -Dm755 "$target/release/praline" "$portable/bin/praline"

root=$stage/root
mkdir -p "$root/opt" "$root/usr/bin"
cp -a "$portable" "$root/opt/praline"
ln -s /opt/praline/bin/praline "$root/usr/bin/praline"
install -d "$root/usr/share/applications" "$root/usr/share/metainfo"
sed 's|^Exec=praline |Exec=/opt/praline/bin/praline |' packaging/linux/praline.desktop \
    > "$root/usr/share/applications/dev.praline.wallet.desktop"
sed "s|@VERSION@|$version|" packaging/linux/praline.metainfo.xml.in \
    > "$root/usr/share/metainfo/dev.praline.wallet.metainfo.xml"
for s in 16 24 32 48 64 128 256 512 1024; do
    install -Dm644 "packaging/icons/$s.png" "$root/usr/share/icons/hicolor/${s}x${s}/apps/dev.praline.wallet.png"
done
