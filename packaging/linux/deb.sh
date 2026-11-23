#!/usr/bin/env bash
# Build dist/praline_<version>_amd64.deb from dist/stage/root (run packaging/linux/stage.sh first).
# Needs dpkg-deb. Usage: packaging/linux/deb.sh
set -euo pipefail
cd "$(dirname "$0")/../.."
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)
dir=$(mktemp -d)/praline
cp -a dist/stage/root "$dir"
mkdir -p "$dir/DEBIAN"
cat > "$dir/DEBIAN/control" <<CONTROL
Package: praline
Version: $version
Architecture: amd64
Maintainer: andunie <andunie@cassis.cash>
Installed-Size: $(du -sk "$dir" | cut -f1)
Depends: libc6 (>= 2.35), libstdc++6, libgcc-s1, libssl3, libfontconfig1, libfreetype6, libegl1, libgl1, libxkbcommon0
Recommends: libwayland-client0, libwayland-egl1, libx11-xcb1, libxcursor1, libxi6, libxrandr2
Section: net
Priority: optional
Homepage: https://github.com/andunieee/praline
Description: A Cashu wallet for desktop and Android
 Praline keeps mints, proofs and transactions, sends and receives cashu tokens, deposits and
 withdraws over Lightning or onchain, and pays Cassis orders through the Cassis Order Protocol.
CONTROL
cat > "$dir/DEBIAN/postinst" <<'SCRIPT'
#!/bin/sh
set -e
command -v update-desktop-database >/dev/null && update-desktop-database -q /usr/share/applications || true
command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -q -t /usr/share/icons/hicolor || true
SCRIPT
chmod 755 "$dir/DEBIAN/postinst"
cp "$dir/DEBIAN/postinst" "$dir/DEBIAN/postrm"
mkdir -p dist
dpkg-deb --root-owner-group --build "$dir" "dist/praline_${version}_amd64.deb"
